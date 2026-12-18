//! The application shell: title strip, nav rail, content viewport, status bar.
//!
//! The shell owns navigation, the pager, the theme switches and the glass
//! budget. It owns no I/O. Feed cards are view models built by the binary from
//! parsed fixtures; the shell never sees `tiktok-parser` or `tiktok-app`.
//!
//! The visual system follows the ytm-rs reference (GPL-3.0) for layout and
//! motion techniques; see `NOTICE` and ADR-0002.
//!
//! Phase 1 rule: a route whose capability is gated renders a designed state,
//! and a gated control has no callback path. The only spinner is the loading
//! overlay shown over the poster while the active clip waits for its first
//! decoded frame.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use egui::{
    Align, Align2, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, Vec2,
    ViewportCommand,
};
use tiktok_core::{Capability, CapabilityMap, DefaultCapabilityMap};

use crate::color;
use crate::gallery;
use crate::glass::{self, GlassBudget};
use crate::i18n::Language;
use crate::pager::Pager;
use crate::poster;
use crate::theme::Theme;
use crate::tokens::ThemeMode;
use crate::widgets;
use crate::{CapabilityState, Route, state_for};

/// The data the shell needs for one feed item, already parsed and mapped by the
/// binary. No URL is fetched from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedCard {
    pub id: String,
    pub author_handle: String,
    pub author_name: String,
    pub caption: String,
    pub hashtags: Vec<String>,
    pub music: Option<String>,
    pub likes: u64,
    pub comments: u64,
    pub shares: u64,
    pub plays: u64,
    pub duration_s: u32,
    pub width: u32,
    pub height: u32,
    /// Pre-formatted publish date (`dd/mm/yyyy`), or `None` when the fixture
    /// did not carry `create_time`.
    pub published: Option<String>,
}

impl FeedCard {
    pub fn short_caption(&self, max_chars: usize) -> String {
        let caption = self.caption.trim();
        if caption.chars().count() <= max_chars {
            return caption.to_owned();
        }
        let mut short: String = caption.chars().take(max_chars.saturating_sub(1)).collect();
        short.push('…');
        short
    }
}

/// One item in the local saved/liked/history library, already mapped from the
/// SQLite snapshot by the binary. The shell owns no storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryItemView {
    pub card: FeedCard,
    pub liked: bool,
    pub bookmarked: bool,
    pub saved_at: Option<u64>,
    pub last_viewed_at: Option<u64>,
    pub cached_at: Option<u64>,
    pub view_count: u64,
}

/// A local library mutation raised by the shell. The binary drains these after
/// painting and persists them to SQLite; nothing syncs to a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryIntent {
    /// The active feed item was shown; count a local history view.
    Viewed(FeedCard),
    /// Set or clear the local like flag on an item.
    SetLiked { card: FeedCard, liked: bool },
    /// Set or clear the local bookmark flag on an item.
    SetBookmarked { card: FeedCard, bookmarked: bool },
    /// Clear local watch history while keeping saved/liked/cached entries.
    ClearHistory,
}

/// One signed-in social mutation raised by the shell. The binary drains these
/// and signs/posts them with the persisted TikTok session cookies and
/// `tt_csrf_token`. The local library mutation is always queued alongside as
/// the offline fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocialIntent {
    /// Like or unlike one item on TikTok.
    Like { aweme_id: String, liked: bool },
    /// Bookmark or unbookmark one item on TikTok.
    Bookmark { aweme_id: String, bookmarked: bool },
    /// Follow or unfollow one account on TikTok.
    Follow {
        user_id: String,
        sec_uid: String,
        follow: bool,
    },
    /// Publish a comment on one item.
    CommentPublish { aweme_id: String, text: String },
}

/// One upload-route action raised by the shell. The binary owns the native
/// file picker and the authenticated upload flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadIntent {
    /// Open the native MP4 picker.
    PickFile,
    /// Upload the chosen MP4 with the caption.
    Upload { path: String, caption: String },
}

/// The keyboard presses read once per frame by [`Shell::handle_shortcuts`].
#[derive(Debug, Clone, Copy, Default)]
struct ShortcutPresses {
    help: bool,
    alt_left: bool,
    alt_right: bool,
    gallery: bool,
    search_focus: bool,
    escape: bool,
    space: bool,
    left: bool,
    right: bool,
    next: bool,
    previous: bool,
    mute: bool,
    like: bool,
    comments: bool,
    hide: bool,
    fullscreen: bool,
}

/// One read-only public comment, already mapped by the binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentView {
    pub author: String,
    pub text: String,
    pub likes: u64,
    pub replies: u64,
}

/// The read-only comment thread loaded for one feed item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentThread {
    pub item_id: String,
    pub total: u64,
    pub comments: Vec<CommentView>,
}

/// The profile header, already mapped by the binary. The first fields come
/// from the public SSR page; `user_id` and `sec_uid` let authenticated actions
/// (follow and the video grid) address the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileView {
    pub handle: String,
    pub user_id: String,
    pub sec_uid: String,
    pub nickname: String,
    pub verified: bool,
    pub signature: String,
    pub followers: u64,
    pub following: u64,
    pub likes: u64,
    pub videos: u64,
}

/// One trending suggestion from the public suggest route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestionView {
    pub word: String,
    pub group_id: Option<String>,
}

/// One user result from the signed general search route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchUserView {
    pub user_id: String,
    pub unique_id: String,
    pub nickname: String,
    pub signature: String,
    pub verified: bool,
    pub sec_uid: Option<String>,
}

/// How the nav rail is presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavMode {
    /// Follow the window width (expanded ≥1100, rail ≥760, hidden below).
    Auto,
    Expanded,
    Rail,
    Hidden,
}

impl NavMode {
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Expanded,
            Self::Expanded => Self::Rail,
            Self::Rail => Self::Hidden,
            Self::Hidden => Self::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Expanded => "expanded",
            Self::Rail => "rail",
            Self::Hidden => "hidden",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "expanded" => Some(Self::Expanded),
            "rail" => Some(Self::Rail),
            "hidden" => Some(Self::Hidden),
            _ => None,
        }
    }

    pub fn effective(self, width: f32) -> Self {
        match self {
            Self::Auto if width >= 1100.0 => Self::Expanded,
            Self::Auto if width >= 760.0 => Self::Rail,
            Self::Auto => Self::Hidden,
            explicit => explicit,
        }
    }

    pub fn width(self) -> f32 {
        match self {
            Self::Expanded => 240.0,
            Self::Rail => 72.0,
            Self::Auto | Self::Hidden => 0.0,
        }
    }
}

/// One icon action in the header's right cluster.
///
/// Phase 1 has no live network or session, so each action raises
/// [`HeaderEvent::Gated`] with a localized explanation instead of failing after
/// the click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderAction {
    TopUp,
    Apps,
    Wallpaper,
    Notifications,
    Messages,
    Upload,
}

impl HeaderAction {
    /// Spec order, left to right.
    pub const ALL: [Self; 6] = [
        Self::TopUp,
        Self::Apps,
        Self::Wallpaper,
        Self::Notifications,
        Self::Messages,
        Self::Upload,
    ];

    /// Most important first. When the window cannot fit all six icons the
    /// shell keeps the highest-priority ones rather than clipping the row.
    const PRIORITY: [Self; 6] = [
        Self::Upload,
        Self::Notifications,
        Self::Messages,
        Self::Apps,
        Self::Wallpaper,
        Self::TopUp,
    ];

    pub fn label(self, language: Language) -> &'static str {
        match self {
            Self::TopUp => language.pick("Nạp kim cương", "Buy coins"),
            Self::Apps => language.pick("Ứng dụng", "Apps"),
            Self::Wallpaper => language.pick("Hình nền", "Wallpaper"),
            Self::Notifications => language.pick("Thông báo", "Notifications"),
            Self::Messages => language.pick("Tin nhắn", "Messages"),
            Self::Upload => language.pick("Đăng video", "Upload video"),
        }
    }

    fn icon(self) -> widgets::Icon {
        match self {
            Self::TopUp => widgets::Icon::Diamond,
            Self::Apps => widgets::Icon::Apps,
            Self::Wallpaper => widgets::Icon::Wallpaper,
            Self::Notifications => widgets::Icon::Bell,
            Self::Messages => widgets::Icon::Comment,
            Self::Upload => widgets::Icon::Video,
        }
    }

    fn badge(self) -> Option<widgets::Badge> {
        match self {
            Self::Apps => Some(widgets::Badge::Text("NEW")),
            Self::Upload => Some(widgets::Badge::Dot),
            _ => None,
        }
    }
}

/// A user intent raised by the header. The shell applies these after the panel
/// closure so the header itself stays a pure layout function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderEvent {
    /// Enter in the field or the "Tìm kiếm" button.
    Search(String),
    /// The explicit sign-in button.
    Login,
    /// The explicit sign-out button.
    Logout,
    /// The header upload action navigates to the upload route.
    Upload,
    /// An icon that is not implemented in this shell yet.
    Gated(HeaderAction),
}

/// A generated poster plus its pre-blurred backdrop.
#[derive(Clone)]
struct CardArt {
    #[allow(dead_code)]
    poster: egui::TextureHandle,
    blur: egui::TextureHandle,
    accent: Color32,
}

/// Audio state reported by the media engine: the container track plus the sink
/// that is actually driving the master playback clock.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackAudioUi {
    pub codec: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    /// `device`, `silent` (null sink) or `silent (device unavailable)`.
    pub output: String,
    /// True while consumed audio frames own the playback clock.
    pub master_clock: bool,
    /// Predicted device output latency (0 for the null sink).
    pub latency_ms: f32,
    pub underruns: u64,
    pub pcm_frames: u64,
    /// Sink/decoder diagnostic, e.g. why the null sink was used.
    pub error: Option<String>,
}

/// Where the bytes behind the active clip came from. The binary pushes this;
/// the shell only renders the localized chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackSourceUi {
    /// Fetched from the allow-listed CDN in this session.
    Streaming,
    /// Read from the bounded disk cache.
    Cached,
    /// Explicit `--media` local file opened by the user.
    LocalFile,
}

fn source_label(language: Language, source: PlaybackSourceUi) -> &'static str {
    match (language, source) {
        (Language::Vi, PlaybackSourceUi::Streaming) => "Phát trực tuyến",
        (Language::En, PlaybackSourceUi::Streaming) => "Streaming",
        (Language::Vi, PlaybackSourceUi::Cached) => "Đã lưu",
        (Language::En, PlaybackSourceUi::Cached) => "Cached",
        (Language::Vi, PlaybackSourceUi::LocalFile) => "Tệp cục bộ",
        (Language::En, PlaybackSourceUi::LocalFile) => "Local file",
    }
}

/// Media-cache occupancy supplied by the binary for the Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheStatusUi {
    pub entries: u64,
    pub bytes: u64,
    pub budget: u64,
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Read-only playback state pushed by the binary's real media engine. When
/// installed for the active item the shell renders the engine's clock instead
/// of its fixture clock.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackUiSnapshot {
    pub item_id: String,
    pub position_s: f64,
    pub duration_s: f64,
    pub playing: bool,
    pub ended: bool,
    pub buffering: bool,
    pub width: u32,
    pub height: u32,
    pub decoded_frames: u64,
    pub dropped_frames: u64,
    pub queue_len: usize,
    pub max_queue: usize,
    pub audio: Option<PlaybackAudioUi>,
    /// Where the active clip's bytes came from, when known.
    pub source: Option<PlaybackSourceUi>,
    /// Why audio was disabled while video still plays, if it was.
    pub audio_error: Option<String>,
    pub error: Option<String>,
    /// A paused seek/preview frame has been requested but not delivered yet.
    pub preview_pending: bool,
    /// Background media/cover jobs are still in flight and need polling.
    pub background_pending: bool,
}

/// Human-readable sink/clock diagnostics for the control-bar tooltip.
fn audio_tooltip(language: Language, snapshot: &PlaybackUiSnapshot) -> String {
    if let Some(error) = &snapshot.audio_error {
        return format!(
            "{}: {error}",
            language.pick("Âm thanh bị tắt", "Audio disabled")
        );
    }
    let Some(audio) = &snapshot.audio else {
        return language
            .pick("Không có track âm thanh", "No audio track")
            .to_owned();
    };
    let clock = if audio.master_clock {
        language.pick("đồng hồ âm thanh", "audio clock")
    } else {
        language.pick("đồng hồ thời gian", "wall clock")
    };
    let output = match audio.output.as_str() {
        "device" => language.pick("loa thiết bị", "device speaker"),
        "silent" => language.pick("im lặng (null sink)", "silent (null sink)"),
        value if value.starts_with("silent (device unavailable)") => language.pick(
            "im lặng (không mở được thiết bị)",
            "silent (device unavailable)",
        ),
        "off" => language.pick("tắt", "off"),
        other => other,
    };
    let mut note = format!(
        "{}: {} · {} Hz · {} ch · {} {} · {} · {:.0} ms · {} {:.1} s",
        language.pick("Âm thanh", "Audio"),
        audio.codec,
        audio.sample_rate_hz,
        audio.channels,
        language.pick("xuất", "output"),
        output,
        clock,
        audio.latency_ms,
        language.pick("đã giải mã", "decoded"),
        audio.pcm_frames as f64 / f64::from(audio.sample_rate_hz.max(1)),
    );
    if let Some(error) = &audio.error {
        note.push_str(&format!(
            " · {}: {error}",
            language.pick("lỗi thiết bị", "device error")
        ));
    }
    note
}

/// One decoded RGBA frame delivered by the binary. The shell uploads it to an
/// egui texture; no GPU or decoder type crosses the boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFrameData {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub pts_ms: i64,
}

/// Latest decoded frame for one feed item, resident as an egui texture.
struct VideoFrameArt {
    texture: egui::TextureHandle,
    width: usize,
    height: usize,
    pts_ms: i64,
    accent: Color32,
    accent_pts_ms: i64,
}

/// Ambient accent is re-sampled from decoded frames at most twice a second.
const VIDEO_ACCENT_INTERVAL_MS: i64 = 500;
/// Feed neighbours whose decoded art/posters/textures stay resident. The
/// active card plus one on each side keeps scroll transitions warm while
/// bounding texture memory to a small constant window.
const CACHE_WINDOW_RADIUS: usize = 1;
/// Background media/cover job poll period while the player is settled paused.
const BACKGROUND_POLL: Duration = Duration::from_millis(50);

/// Environment strings supplied by the binary. The UI does not reach into the
/// OS itself.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    pub data_dir: Option<String>,
    pub fixture: Option<String>,
    pub instance: Option<String>,
    pub version: String,
    /// Which data source supplied this session (live reads or fixture
    /// fallback), plus any redacted fallback reason. Supplied by the binary.
    pub source: Option<String>,
}

impl Environment {
    pub fn phase1() -> Self {
        Self {
            data_dir: None,
            fixture: None,
            instance: None,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            source: None,
        }
    }
}

/// The shell.
pub struct Shell {
    pub route: Route,
    history: Vec<Route>,
    cursor: usize,
    pub nav: NavMode,
    pub language: Language,
    pub theme: Theme,
    pub pager: Pager,
    pub feed: Vec<FeedCard>,
    pub feed_state: CapabilityState,
    pub feed_error: Option<String>,
    /// A background live-feed load-more request is in flight.
    feed_loading_more: bool,
    /// The live feed reported no further fresh items.
    feed_more_exhausted: bool,
    /// Honest load-more failure (for example a WAF challenge).
    feed_more_error: Option<String>,
    /// Short status shown after a load-more attempt.
    feed_more_status: Option<String>,
    /// One-shot intent consumed by the binary to start a load-more job.
    feed_more_requested: bool,
    pub search_query: String,
    /// Signed general search state, keyed by `search_for`.
    search_results: Vec<FeedCard>,
    search_users: Vec<SearchUserView>,
    search_for: Option<String>,
    search_loading: bool,
    search_error: Option<String>,
    /// One-shot search request `(query)` consumed by the binary.
    search_requested: Option<String>,
    pub status_message: Option<String>,
    pub comments_open: bool,
    /// Real read-only comment thread for the active item, when loaded.
    pub comment_thread: Option<CommentThread>,
    /// Honest failure/gated note for the comments request, when it failed.
    pub comments_error: Option<String>,
    /// The item the current comment thread/loading/error state belongs to.
    comments_item: Option<String>,
    /// A comment request for the current item is in flight.
    comments_loading: bool,
    /// One-shot comments request `(item_id)` consumed by the binary.
    comment_request: Option<String>,
    /// Real profile header, when loaded from the public SSR page.
    pub profile: Option<ProfileView>,
    /// Whether a persisted TikTok session is active.
    signed_in: bool,
    /// One-shot explicit header/CTA sign-in and sign-out requests.
    login_requested: bool,
    logout_requested: bool,
    /// Authenticated Following feed state.
    following_feed: Vec<FeedCard>,
    following_loaded: bool,
    following_loading: bool,
    following_more_exhausted: bool,
    following_error: Option<String>,
    following_status: Option<String>,
    following_requested: bool,
    following_more_requested: bool,
    /// Authenticated profile video grid state for `profile_videos_for`.
    profile_videos: Vec<FeedCard>,
    profile_videos_for: Option<String>,
    profile_videos_loading: bool,
    profile_videos_error: Option<String>,
    profile_videos_request: Option<(String, String)>,
    /// Accounts followed in this session, keyed by user id (or handle).
    followed_accounts: HashSet<String>,
    /// Pending signed-in social mutations drained by the binary.
    pending_social: Vec<SocialIntent>,
    /// Draft text of the comment drawer's composer.
    comment_draft: String,
    /// Upload route state.
    upload_path: Option<String>,
    upload_caption: String,
    upload_busy: bool,
    upload_status: Option<String>,
    upload_error: Option<String>,
    pending_upload: Vec<UploadIntent>,
    /// Trending suggestions, when loaded from the public suggest route.
    pub suggestions: Vec<SuggestionView>,
    /// Honest failure/gated note for the suggestions request, when it failed.
    pub suggestions_error: Option<String>,
    pub environment: Environment,
    pub maximized: bool,
    /// Show the diagnostic read-outs in the status bar on a release build too.
    pub show_debug: bool,
    /// Play/pause intent for the theater control bar. The binary maps this to
    /// the real media engine; without an engine snapshot the fixture clock runs.
    pub playing: bool,
    /// Advance to the next item when the clip ends; off loops the current clip.
    pub auto_advance: bool,
    /// Hide the caption/search overlay (the "Xóa chữ" switch).
    pub hide_captions: bool,
    /// Playback speed multiplier.
    pub speed: f32,
    /// Output gain 0.0–1.0, mapped to the engine's sink.
    pub volume: f32,
    /// Mute intent, mapped to the engine's sink (the clock keeps running).
    pub muted: bool,
    /// Whether the viewport is in fullscreen.
    pub fullscreen: bool,
    /// Items whose heart is in the liked state (per card id). Local-only.
    liked: HashSet<String>,
    /// Items whose bookmark is in the saved state (per card id). Local-only.
    bookmarked: HashSet<String>,
    /// Locally bookmarked items, most recently saved first.
    library_saved: Vec<LibraryItemView>,
    /// Locally liked items, most recently saved first.
    library_liked: Vec<LibraryItemView>,
    /// Local watch history, most recently viewed first.
    library_history: Vec<LibraryItemView>,
    /// Local library search results for `local_search_query`.
    local_search_results: Vec<LibraryItemView>,
    /// The query `local_search_results` was computed for.
    local_search_query: String,
    /// Whether the keyboard-shortcut help overlay is open.
    shortcuts_open: bool,
    /// Last feed item emitted as locally viewed, to avoid duplicate intents.
    last_viewed_item: Option<String>,
    /// Pending local library mutations for the binary to persist.
    pending_library: Vec<LibraryIntent>,
    /// Cards whose caption is expanded past the two-line clamp.
    expanded_captions: HashSet<String>,
    /// Decoded cover posters supplied by the binary, keyed by feed item id.
    /// These are real pixels from the cached thumbnail pipeline.
    posters: HashMap<String, poster::Poster>,
    art: HashMap<String, CardArt>,
    /// Decoded video frames waiting to be uploaded, keyed by feed item id.
    video_pending: HashMap<String, VideoFrameData>,
    /// Uploaded video frame textures, keyed by feed item id.
    video_frames: HashMap<String, VideoFrameArt>,
    /// Real playback state supplied by the binary's media engine, if any.
    playback_ui: Option<PlaybackUiSnapshot>,
    /// Bounded media-cache occupancy supplied by the binary, if any.
    pub cache_status: Option<CacheStatusUi>,
    /// Raised by the Settings "clear media cache" action; the binary consumes
    /// it and refreshes [`Self::cache_status`].
    cache_clear_requested: bool,
    /// Pending seek request (seconds) raised by the progress scrub bar.
    pending_seek_s: Option<f64>,
    /// Progress-bar scrub fraction while the pointer is down, if any.
    scrub: Option<f32>,
    /// Embedded brand artwork, uploaded once to the egui context on first paint.
    brand_icon: Option<egui::TextureHandle>,
    budget: GlassBudget,
    ambient: color::TintTransition,
    map: Box<dyn CapabilityMap>,
    applied_theme: Option<(ThemeMode, bool)>,
    snap_started_ms: Option<f64>,
    measured_settle_ms: Option<f32>,
    last_glass: (usize, usize),
    /// Playback clock in seconds for the current fixture item.
    play_position_s: f64,
    /// The feed index the clock belongs to.
    play_index: usize,
}

/// `mm:ss` for the mocked playback clock.
fn clock(seconds: u32) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// Decode the embedded brand artwork into RGBA pixels for egui. No file I/O:
/// the PNG bytes are compiled into the crate.
fn brand_icon_image() -> Option<egui::ColorImage> {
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
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [info.width as usize, info.height as usize],
        &rgba,
    ))
}

/// Fill the four corner notches of a rounded rect with a flat colour.
///
/// egui clips to rectangles, not to rounded rects, so a square-cornered child
/// (the video plate, a full-bleed scrim) paints into the notch outside the
/// rounding. Each notch is the corner square minus the quarter disc: a triangle
/// fan from the corner point to the arc covers exactly that region for any
/// radius, and the caller repaints it with the colour behind the panel.
fn mask_stage_corners(painter: &egui::Painter, rect: Rect, radius: f32, colour: Color32) {
    const SLICES: u32 = 10;
    let r = radius.max(0.0);
    if r <= 0.0 {
        return;
    }
    // Corner point plus the direction the arc sweeps towards.
    let corners = [
        (rect.left_top(), Vec2::new(1.0, 1.0)),
        (rect.right_top(), Vec2::new(-1.0, 1.0)),
        (rect.left_bottom(), Vec2::new(1.0, -1.0)),
        (rect.right_bottom(), Vec2::new(-1.0, -1.0)),
    ];
    for (corner, dir) in corners {
        let centre = corner + dir * r;
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(corner, colour);
        for slice in 0..=SLICES {
            let theta = slice as f32 / SLICES as f32 * std::f32::consts::FRAC_PI_2;
            mesh.colored_vertex(
                egui::pos2(
                    centre.x - dir.x * r * theta.cos(),
                    centre.y - dir.y * r * theta.sin(),
                ),
                colour,
            );
        }
        for slice in 1..=SLICES {
            mesh.add_triangle(0, slice, slice + 1);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Format a Unix timestamp (seconds) as a UTC `dd/mm/yyyy` date, without a
/// calendar crate. Uses Howard Hinnant's civil-from-days algorithm.
fn format_epoch_date(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{day:02}/{month:02}/{year:04}")
}

fn library_meta(language: Language, item: &LibraryItemView, date_ts: Option<u64>) -> String {
    let mut parts = vec![format!("@{}", item.card.author_handle)];
    let mut flags = Vec::new();
    if item.liked {
        flags.push(language.pick("đã thích", "liked"));
    }
    if item.bookmarked {
        flags.push(language.pick("đã lưu", "saved"));
    }
    if item.cached_at.is_some() {
        flags.push(language.pick("đã cache", "cached"));
    }
    if !flags.is_empty() {
        parts.push(flags.join(", "));
    }
    parts.push(match language {
        Language::Vi => format!("{} lượt xem", widgets::format_count(item.view_count)),
        Language::En => format!("{} views", widgets::format_count(item.view_count)),
    });
    if let Some(ts) = date_ts {
        parts.push(format_epoch_date(ts));
    }
    parts.join(" · ")
}

/// Draw one library/search row. Returns `(row_clicked, action_clicked)`.
fn library_row_widget(
    ui: &mut Ui,
    theme: &Theme,
    language: Language,
    item: &LibraryItemView,
    action_label: Option<&str>,
    date_ts: Option<u64>,
) -> (bool, bool) {
    let title = format!("{} @{}", item.card.caption, item.card.author_handle);
    let caption = item.card.short_caption(72);
    let meta = library_meta(language, item, date_ts);
    let mut action_clicked = false;
    let response = widgets::list_row(ui, theme, &title, |ui| {
        let area = ui.available_rect_before_wrap();
        let reserve = if action_label.is_some() { 110.0 } else { 0.0 };
        let info_rect = Rect::from_min_max(
            area.min,
            egui::pos2(
                (area.right() - reserve).max(area.left() + 80.0),
                area.bottom(),
            ),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(info_rect)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_clip_rect(info_rect);
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add(
                    egui::Label::new(
                        RichText::new(&caption)
                            .font(crate::theme::medium(theme.type_.body))
                            .color(theme.colours.text_primary),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(&meta)
                            .font(crate::theme::font(theme.type_.count))
                            .color(theme.colours.text_secondary),
                    )
                    .truncate(),
                );
            },
        );
        if let Some(label) = action_label {
            let button_rect =
                Rect::from_min_max(egui::pos2(info_rect.right(), area.top()), area.max);
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(button_rect)
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| {
                    if widgets::toolbar_button(ui, theme, label).clicked() {
                        action_clicked = true;
                    }
                },
            );
        }
    });
    (response.clicked(), action_clicked)
}

/// Draw one signed search result video row. Returns true when clicked.
fn search_item_row_widget(ui: &mut Ui, theme: &Theme, language: Language, card: &FeedCard) -> bool {
    let title = format!("{} @{}", card.short_caption(72), card.author_handle);
    let caption = card.short_caption(72);
    let meta = match language {
        Language::Vi => format!(
            "@{} · {} thích · {} bình luận · {} lượt xem",
            card.author_handle,
            widgets::format_count(card.likes),
            widgets::format_count(card.comments),
            widgets::format_count(card.plays)
        ),
        Language::En => format!(
            "@{} · {} likes · {} comments · {} plays",
            card.author_handle,
            widgets::format_count(card.likes),
            widgets::format_count(card.comments),
            widgets::format_count(card.plays)
        ),
    };
    widgets::list_row(ui, theme, &title, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.add(
            egui::Label::new(
                RichText::new(&caption)
                    .font(crate::theme::medium(theme.type_.body))
                    .color(theme.colours.text_primary),
            )
            .truncate(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(&meta)
                    .font(crate::theme::font(theme.type_.count))
                    .color(theme.colours.text_secondary),
            )
            .truncate(),
        );
    })
    .clicked()
}

/// Draw one signed search result account row. Returns true when clicked.
fn search_user_row_widget(
    ui: &mut Ui,
    theme: &Theme,
    language: Language,
    user: &SearchUserView,
) -> bool {
    let handle = user.unique_id.trim();
    let nickname = user.nickname.trim();
    let title = match (nickname.is_empty(), handle.is_empty()) {
        (false, false) => format!("{nickname} @{handle}"),
        (false, true) => nickname.to_owned(),
        (true, false) => format!("@{handle}"),
        (true, true) => user.user_id.clone(),
    };
    let mut meta_parts = Vec::new();
    if user.verified {
        meta_parts.push(language.pick("Đã xác minh", "Verified").to_owned());
    }
    if !user.signature.trim().is_empty() {
        meta_parts.push(user.signature.trim().to_owned());
    }
    if meta_parts.is_empty() {
        meta_parts.push(
            language
                .pick("Tài khoản TikTok", "TikTok account")
                .to_owned(),
        );
    }
    let meta = meta_parts.join(" · ");
    widgets::list_row(ui, theme, &title, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.add(
            egui::Label::new(
                RichText::new(&title)
                    .font(crate::theme::medium(theme.type_.body))
                    .color(theme.colours.text_primary),
            )
            .truncate(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(&meta)
                    .font(crate::theme::font(theme.type_.count))
                    .color(theme.colours.text_secondary),
            )
            .truncate(),
        );
    })
    .clicked()
}

impl Shell {
    pub fn new(feed: Vec<FeedCard>) -> Self {
        Self::with_map(feed, Box::new(DefaultCapabilityMap))
    }

    pub fn with_map(feed: Vec<FeedCard>, map: Box<dyn CapabilityMap>) -> Self {
        let theme = Theme::light();
        let ambient = color::TintTransition::new(
            color::default_accent(&theme.colours),
            theme.motion.ambient_ms,
        );
        let mut shell = Self {
            route: Route::ForYou,
            history: vec![Route::ForYou],
            cursor: 0,
            nav: NavMode::Auto,
            language: Language::default(),
            theme,
            pager: Pager::new(feed.len().saturating_sub(1)),
            feed: Vec::new(),
            feed_state: CapabilityState::Empty("no fixture loaded"),
            feed_error: None,
            feed_loading_more: false,
            feed_more_exhausted: false,
            feed_more_error: None,
            feed_more_status: None,
            feed_more_requested: false,
            search_query: String::new(),
            search_results: Vec::new(),
            search_users: Vec::new(),
            search_for: None,
            search_loading: false,
            search_error: None,
            search_requested: None,
            status_message: None,
            comments_open: false,
            comment_thread: None,
            comments_error: None,
            comments_item: None,
            comments_loading: false,
            comment_request: None,
            profile: None,
            signed_in: false,
            login_requested: false,
            logout_requested: false,
            following_feed: Vec::new(),
            following_loaded: false,
            following_loading: false,
            following_more_exhausted: false,
            following_error: None,
            following_status: None,
            following_requested: false,
            following_more_requested: false,
            profile_videos: Vec::new(),
            profile_videos_for: None,
            profile_videos_loading: false,
            profile_videos_error: None,
            profile_videos_request: None,
            followed_accounts: HashSet::new(),
            pending_social: Vec::new(),
            comment_draft: String::new(),
            upload_path: None,
            upload_caption: String::new(),
            upload_busy: false,
            upload_status: None,
            upload_error: None,
            pending_upload: Vec::new(),
            suggestions: Vec::new(),
            suggestions_error: None,
            environment: Environment::phase1(),
            maximized: false,
            show_debug: false,
            playing: true,
            auto_advance: false,
            hide_captions: false,
            speed: 1.0,
            volume: 1.0,
            muted: false,
            fullscreen: false,
            liked: HashSet::new(),
            bookmarked: HashSet::new(),
            library_saved: Vec::new(),
            library_liked: Vec::new(),
            library_history: Vec::new(),
            local_search_results: Vec::new(),
            local_search_query: String::new(),
            shortcuts_open: false,
            last_viewed_item: None,
            pending_library: Vec::new(),
            expanded_captions: HashSet::new(),
            posters: HashMap::new(),
            art: HashMap::new(),
            video_pending: HashMap::new(),
            video_frames: HashMap::new(),
            playback_ui: None,
            cache_status: None,
            cache_clear_requested: false,
            pending_seek_s: None,
            scrub: None,
            brand_icon: None,
            budget: GlassBudget::new(4),
            ambient,
            map,
            applied_theme: None,
            snap_started_ms: None,
            measured_settle_ms: None,
            last_glass: (0, 0),
            play_position_s: 0.0,
            play_index: 0,
        };
        shell.set_feed(feed);
        shell
    }

    pub fn set_feed(&mut self, feed: Vec<FeedCard>) {
        self.art.clear();
        self.posters.clear();
        self.video_pending.clear();
        self.video_frames.clear();
        self.playback_ui = None;
        self.pending_seek_s = None;
        self.scrub = None;
        self.play_position_s = 0.0;
        self.play_index = 0;
        self.last_viewed_item = None;
        self.expanded_captions.clear();
        self.feed_loading_more = false;
        self.feed_more_exhausted = false;
        self.feed_more_error = None;
        self.feed_more_status = None;
        self.feed_more_requested = false;
        self.pager = Pager::new(feed.len().saturating_sub(1));
        self.pager.set_reduced_motion(self.theme.reduced_motion);
        self.feed_state = if feed.is_empty() {
            CapabilityState::Empty("no fixture items were parsed")
        } else {
            state_for(self.map.as_ref(), Capability::FeedSample)
        };
        self.feed = feed;
    }

    /// Consume the one-shot load-more request raised when the viewer crosses
    /// the feed's prefetch threshold. The binary turns it into a background
    /// live fetch.
    pub fn take_feed_more_request(&mut self) -> bool {
        std::mem::take(&mut self.feed_more_requested)
    }

    /// Mark the background load-more state. While loading, the prefetch
    /// trigger is suppressed and stale status/error labels are cleared.
    pub fn set_feed_loading_more(&mut self, loading: bool) {
        self.feed_loading_more = loading;
        if loading {
            self.feed_more_error = None;
            self.feed_more_status = None;
        }
    }

    /// Append newly fetched cards, dropping ids already in the feed (and
    /// duplicates inside the batch). Returns how many cards were added and
    /// extends the pager so the new items are reachable by scroll/keys.
    pub fn append_feed(&mut self, cards: Vec<FeedCard>) -> usize {
        let mut added = 0;
        for card in cards {
            if card.id.is_empty() || self.feed.iter().any(|existing| existing.id == card.id) {
                continue;
            }
            self.feed.push(card);
            added += 1;
        }
        if added > 0 {
            self.pager.set_max_index(self.feed.len().saturating_sub(1));
            self.feed_more_exhausted = false;
            self.feed_more_error = None;
        }
        added
    }

    /// Complete a load-more attempt. When the source reports no continuation,
    /// the shell shows an honest "no more" status instead of retrying forever.
    pub fn finish_feed_more(&mut self, has_more: bool, status: Option<String>) {
        self.feed_loading_more = false;
        self.feed_more_requested = false;
        self.feed_more_error = None;
        self.feed_more_exhausted = !has_more;
        self.feed_more_status = status.or_else(|| {
            if has_more {
                None
            } else {
                Some(match self.language {
                    Language::Vi => "Không còn video mới để tải".to_owned(),
                    Language::En => "No more new videos to load".to_owned(),
                })
            }
        });
    }

    /// Record why load-more failed. Automatic retries stay suppressed while
    /// the viewer remains past the prefetch threshold, so a WAF challenge is
    /// not hammered.
    pub fn fail_feed_more(&mut self, message: impl Into<String>) {
        self.feed_loading_more = false;
        self.feed_more_requested = false;
        self.feed_more_exhausted = false;
        self.feed_more_status = None;
        self.feed_more_error = Some(message.into());
    }

    pub fn map(&self) -> &dyn CapabilityMap {
        self.map.as_ref()
    }

    pub fn last_glass(&self) -> (usize, usize) {
        self.last_glass
    }

    pub fn measured_settle_ms(&self) -> Option<f32> {
        self.measured_settle_ms
    }

    pub fn navigate(&mut self, route: Route) {
        if self.route == route {
            return;
        }
        self.history.truncate(self.cursor + 1);
        self.history.push(route.clone());
        self.cursor = self.history.len() - 1;
        self.route = route;
        self.comments_open = false;
        self.status_message = None;
        if self.route != Route::ForYou {
            self.last_viewed_item = None;
        }
    }

    pub fn back(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        self.route = self.history[self.cursor].clone();
        self.comments_open = false;
        if self.route != Route::ForYou {
            self.last_viewed_item = None;
        }
        true
    }

    pub fn forward(&mut self) -> bool {
        if self.cursor + 1 >= self.history.len() {
            return false;
        }
        self.cursor += 1;
        self.route = self.history[self.cursor].clone();
        self.comments_open = false;
        if self.route != Route::ForYou {
            self.last_viewed_item = None;
        }
        true
    }

    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    pub fn set_theme(&mut self, mode: ThemeMode) {
        self.theme.set_mode(mode);
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    pub fn toggle_language(&mut self) {
        self.language = self.language.next();
    }

    pub fn toggle_theme(&mut self) {
        self.theme.toggle_mode();
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.theme.set_reduced_motion(reduced);
        self.pager.set_reduced_motion(reduced);
        if reduced {
            let now = self.ambient_stamp();
            self.ambient.jump(self.ambient.target(), now);
        }
    }

    pub fn set_glass_enabled(&mut self, enabled: bool) {
        self.theme.glass.enabled = enabled;
    }

    pub fn set_nav(&mut self, nav: NavMode) {
        self.nav = nav;
    }

    pub fn set_search_query(&mut self, query: impl Into<String>) {
        self.search_query = query.into();
    }

    /// Install the local library lists and synchronize the heart/bookmark
    /// states from the persisted rows. The lists come from SQLite via the
    /// binary; the shell only renders them.
    pub fn set_library(
        &mut self,
        saved: Vec<LibraryItemView>,
        liked_items: Vec<LibraryItemView>,
        history: Vec<LibraryItemView>,
    ) {
        let mut liked = HashSet::new();
        let mut bookmarked = HashSet::new();
        for item in saved.iter().chain(liked_items.iter()).chain(history.iter()) {
            if item.liked {
                liked.insert(item.card.id.clone());
            }
            if item.bookmarked {
                bookmarked.insert(item.card.id.clone());
            }
        }
        // Rows in the dedicated lists keep their own flags authoritative.
        for item in &saved {
            if item.bookmarked {
                bookmarked.insert(item.card.id.clone());
            }
        }
        for item in &liked_items {
            if item.liked {
                liked.insert(item.card.id.clone());
            }
        }
        self.liked = liked;
        self.bookmarked = bookmarked;
        self.library_saved = saved;
        self.library_liked = liked_items;
        self.library_history = history;
    }

    pub fn library_saved(&self) -> &[LibraryItemView] {
        &self.library_saved
    }

    pub fn library_liked(&self) -> &[LibraryItemView] {
        &self.library_liked
    }

    pub fn library_history(&self) -> &[LibraryItemView] {
        &self.library_history
    }

    /// Install local search results for `query`. The binary computes them with
    /// the store's normalized local search on every frame the query changes.
    pub fn set_local_search_results(
        &mut self,
        query: impl Into<String>,
        results: Vec<LibraryItemView>,
    ) {
        self.local_search_query = query.into();
        self.local_search_results = results;
    }

    /// Drain local library mutations raised since the last call.
    pub fn take_library_intents(&mut self) -> Vec<LibraryIntent> {
        std::mem::take(&mut self.pending_library)
    }

    /// Whether a persisted TikTok session is active.
    pub fn is_signed_in(&self) -> bool {
        self.signed_in
    }

    /// Update the signed-in state from the binary. Signing out clears every
    /// signed-in surface and raises no network request by itself.
    pub fn set_signed_in(&mut self, signed: bool) {
        self.signed_in = signed;
        self.login_requested = false;
        self.logout_requested = false;
        if !signed {
            self.following_feed.clear();
            self.following_loaded = false;
            self.following_loading = false;
            self.following_more_exhausted = false;
            self.following_error = None;
            self.following_status = None;
            self.following_requested = false;
            self.following_more_requested = false;
            self.profile_videos.clear();
            self.profile_videos_for = None;
            self.profile_videos_loading = false;
            self.profile_videos_error = None;
            self.profile_videos_request = None;
            self.followed_accounts.clear();
            self.pending_social.clear();
            self.comment_draft.clear();
            self.comment_thread = None;
            self.comments_error = None;
            self.comments_item = None;
            self.comments_loading = false;
            self.comment_request = None;
            self.search_results.clear();
            self.search_users.clear();
            self.search_for = None;
            self.search_loading = false;
            self.search_error = None;
            self.search_requested = None;
            self.upload_path = None;
            self.upload_caption.clear();
            self.upload_busy = false;
            self.upload_status = None;
            self.upload_error = None;
            self.pending_upload.clear();
        }
    }

    /// Raise the explicit sign-in request consumed by the binary's WebView login.
    pub fn request_login(&mut self) {
        if !self.signed_in {
            self.login_requested = true;
        }
    }

    /// Consume the one-shot sign-in request.
    pub fn take_login_request(&mut self) -> bool {
        std::mem::take(&mut self.login_requested)
    }

    /// Consume the one-shot sign-out request.
    pub fn take_logout_request(&mut self) -> bool {
        std::mem::take(&mut self.logout_requested)
    }

    /// Drain signed-in social mutations raised since the last call.
    pub fn take_social_intents(&mut self) -> Vec<SocialIntent> {
        std::mem::take(&mut self.pending_social)
    }

    /// Drain upload-route actions raised since the last call.
    pub fn take_upload_intents(&mut self) -> Vec<UploadIntent> {
        std::mem::take(&mut self.pending_upload)
    }

    /// The loaded authenticated Following feed cards.
    pub fn following_feed(&self) -> &[FeedCard] {
        &self.following_feed
    }

    /// Consume the one-shot initial Following feed request.
    pub fn take_following_request(&mut self) -> bool {
        std::mem::take(&mut self.following_requested)
    }

    /// Consume the one-shot Following "load more" request.
    pub fn take_following_more_request(&mut self) -> bool {
        std::mem::take(&mut self.following_more_requested)
    }

    /// Mark the Following request in flight (suppresses auto-retry and clears
    /// stale error/status labels).
    pub fn set_following_loading(&mut self, loading: bool) {
        self.following_loading = loading;
        if loading {
            self.following_error = None;
            self.following_status = None;
        }
    }

    /// Install the first page of the authenticated Following feed.
    pub fn set_following_feed(&mut self, cards: Vec<FeedCard>, has_more: bool) {
        self.following_feed = cards;
        self.following_loaded = true;
        self.following_loading = false;
        self.following_error = None;
        self.following_status = None;
        self.following_more_exhausted = !has_more;
        self.following_requested = false;
        self.following_more_requested = false;
    }

    /// Append a Following page, dropping ids already shown. Returns how many
    /// fresh cards were added.
    pub fn append_following_feed(&mut self, cards: Vec<FeedCard>, has_more: bool) -> usize {
        let mut added = 0;
        for card in cards {
            if card.id.is_empty()
                || self
                    .following_feed
                    .iter()
                    .any(|existing| existing.id == card.id)
            {
                continue;
            }
            self.following_feed.push(card);
            added += 1;
        }
        self.following_loaded = true;
        self.following_loading = false;
        self.following_more_exhausted = !has_more;
        self.following_more_requested = false;
        self.following_error = None;
        self.following_status = if added == 0 {
            Some(
                self.language
                    .pick(
                        "Không có video mới trong lần tải này",
                        "No new videos in this page",
                    )
                    .to_owned(),
            )
        } else {
            None
        };
        added
    }

    /// Record why the Following request failed. With an empty feed the error
    /// replaces the list and the Retry button clears it; with cards already on
    /// screen it becomes a status line so the visible feed stays usable.
    pub fn fail_following(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.following_loading = false;
        self.following_requested = false;
        self.following_more_requested = false;
        self.following_more_exhausted = false;
        self.following_status = None;
        if self.following_feed.is_empty() {
            self.following_loaded = false;
            self.following_error = Some(message);
        } else {
            self.following_error = None;
            self.following_status = Some(message);
        }
    }

    fn retry_following(&mut self) {
        self.following_error = None;
        self.following_status = None;
        self.following_loaded = false;
        self.following_loading = false;
        self.following_requested = false;
    }

    /// The loaded profile video cards.
    pub fn profile_videos(&self) -> &[FeedCard] {
        &self.profile_videos
    }

    /// Consume the one-shot profile video request `(handle, sec_uid)`.
    pub fn take_profile_videos_request(&mut self) -> Option<(String, String)> {
        self.profile_videos_request.take()
    }

    /// Install profile videos for `handle` (ignored when the viewer moved on).
    pub fn set_profile_videos(&mut self, handle: &str, cards: Vec<FeedCard>) {
        if self.profile_videos_for.as_deref() != Some(handle) {
            return;
        }
        self.profile_videos = cards;
        self.profile_videos_loading = false;
        self.profile_videos_error = None;
    }

    /// Record why profile videos failed for `handle`.
    pub fn fail_profile_videos(&mut self, handle: &str, message: impl Into<String>) {
        if self.profile_videos_for.as_deref() != Some(handle) {
            return;
        }
        self.profile_videos_loading = false;
        self.profile_videos_error = Some(message.into());
    }

    fn retry_profile_videos(&mut self, handle: &str) {
        let Some(profile) = self
            .profile
            .as_ref()
            .filter(|profile| profile.handle.eq_ignore_ascii_case(handle))
            .cloned()
        else {
            return;
        };
        if profile.sec_uid.is_empty() {
            return;
        }
        self.profile_videos.clear();
        self.profile_videos_for = Some(handle.to_owned());
        self.profile_videos_loading = true;
        self.profile_videos_error = None;
        self.profile_videos_request = Some((handle.to_owned(), profile.sec_uid));
    }

    /// Install the selected MP4 path from the native file picker.
    pub fn set_upload_path(&mut self, path: impl Into<String>) {
        self.upload_path = Some(path.into());
        self.upload_error = None;
        self.upload_status = None;
    }

    /// Mark the upload worker busy/idle.
    pub fn set_upload_busy(&mut self, busy: bool) {
        self.upload_busy = busy;
        if busy {
            self.upload_error = None;
            self.upload_status = None;
        }
    }

    /// Report a completed upload.
    pub fn set_upload_status(&mut self, message: impl Into<String>) {
        self.upload_busy = false;
        self.upload_error = None;
        self.upload_status = Some(message.into());
    }

    /// Report a failed upload.
    pub fn set_upload_error(&mut self, message: impl Into<String>) {
        self.upload_busy = false;
        self.upload_status = None;
        self.upload_error = Some(message.into());
    }

    fn submit_comment(&mut self, aweme_id: &str) {
        if !self.signed_in {
            self.request_login();
            return;
        }
        let text = self.comment_draft.trim().to_owned();
        if text.is_empty() || text.chars().count() > 2400 {
            return;
        }
        self.comment_draft.clear();
        self.pending_social.push(SocialIntent::CommentPublish {
            aweme_id: aweme_id.to_owned(),
            text,
        });
        self.status_message = Some(
            self.language
                .pick("Đang gửi bình luận...", "Publishing comment...")
                .to_owned(),
        );
    }

    fn pick_upload_file(&mut self) {
        self.pending_upload.push(UploadIntent::PickFile);
    }

    fn submit_upload(&mut self) {
        if !self.signed_in || self.upload_busy {
            return;
        }
        let Some(path) = self.upload_path.clone() else {
            return;
        };
        if path.trim().is_empty() {
            return;
        }
        self.pending_upload.push(UploadIntent::Upload {
            path,
            caption: self.upload_caption.trim().to_owned(),
        });
    }

    fn toggle_follow_profile(&mut self, handle: &str) {
        if !self.signed_in {
            self.request_login();
            return;
        }
        let Some(profile) = self
            .profile
            .as_ref()
            .filter(|profile| profile.handle.eq_ignore_ascii_case(handle))
            .cloned()
        else {
            return;
        };
        if profile.user_id.is_empty() && profile.sec_uid.is_empty() {
            return;
        }
        let key = if profile.user_id.is_empty() {
            profile.sec_uid.clone()
        } else {
            profile.user_id.clone()
        };
        let follow = if self.followed_accounts.contains(&key) {
            self.followed_accounts.remove(&key);
            false
        } else {
            self.followed_accounts.insert(key);
            true
        };
        self.pending_social.push(SocialIntent::Follow {
            user_id: profile.user_id,
            sec_uid: profile.sec_uid,
            follow,
        });
        self.status_message = Some(match self.language {
            Language::Vi => {
                if follow {
                    format!("Đang theo dõi @{handle}")
                } else {
                    format!("Đã bỏ theo dõi @{handle}")
                }
            }
            Language::En => {
                if follow {
                    format!("Following @{handle}")
                } else {
                    format!("Unfollowed @{handle}")
                }
            }
        });
    }

    /// Give one feed item its real decoded cover pixels. The next frame
    /// rebuilds that item's texture and ambient accent from the image; the
    /// deterministic placeholder stays the fallback when no cover is set.
    pub fn set_card_poster(
        &mut self,
        id: &str,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    ) -> bool {
        if width == 0 || height == 0 || width.saturating_mul(height).saturating_mul(4) != rgba.len()
        {
            return false;
        }
        self.posters.insert(
            id.to_owned(),
            poster::Poster::from_rgba(width, height, rgba),
        );
        self.art.remove(id);
        true
    }

    /// Install (or clear) the real playback state pushed by the binary's media
    /// engine. With no snapshot the shell keeps its Phase 1 fixture clock.
    pub fn set_playback_ui(&mut self, snapshot: Option<PlaybackUiSnapshot>) {
        if snapshot.is_none() {
            self.scrub = None;
        }
        self.playback_ui = snapshot;
    }

    pub fn playback_ui(&self) -> Option<&PlaybackUiSnapshot> {
        self.playback_ui.as_ref()
    }

    /// Queue one decoded RGBA frame for a feed item. The next paint uploads it
    /// into that item's video texture (reusing the existing texture).
    pub fn set_card_video_frame(
        &mut self,
        id: &str,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
        pts_ms: i64,
    ) -> bool {
        if width == 0
            || height == 0
            || width.checked_mul(height).and_then(|n| n.checked_mul(4)) != Some(rgba.len())
        {
            return false;
        }
        self.video_pending.insert(
            id.to_owned(),
            VideoFrameData {
                width,
                height,
                rgba,
                pts_ms,
            },
        );
        true
    }

    /// Drop an item's decoded video frame and texture (called when the binary
    /// tears down that item's decoder).
    pub fn clear_video_frame(&mut self, id: &str) {
        self.video_pending.remove(id);
        self.video_frames.remove(id);
    }

    /// Presentation timestamp (milliseconds) of the frame currently resident
    /// for one item, if any.
    pub fn video_frame_pts_ms(&self, id: &str) -> Option<i64> {
        self.video_frames.get(id).map(|frame| frame.pts_ms)
    }

    /// Consume the latest seek request raised by the scrub bar, in seconds.
    pub fn take_seek_request(&mut self) -> Option<f64> {
        self.pending_seek_s.take()
    }

    /// Install the media-cache occupancy shown in Settings.
    pub fn set_cache_status(&mut self, status: Option<CacheStatusUi>) {
        self.cache_status = status;
    }

    /// Consume the Settings "clear media cache" request.
    pub fn take_cache_clear_request(&mut self) -> bool {
        std::mem::take(&mut self.cache_clear_requested)
    }

    pub fn request_cache_clear(&mut self) {
        self.cache_clear_requested = true;
    }

    /// Request a seek to `seconds` (clamped at zero). The binary consumes this
    /// through [`Self::take_seek_request`]; without an external snapshot the
    /// fixture clock also jumps immediately.
    pub fn seek_to(&mut self, seconds: f64) -> bool {
        if !seconds.is_finite() {
            return false;
        }
        let seconds = seconds.max(0.0);
        self.pending_seek_s = Some(seconds);
        if self.playback_ui.is_none() {
            self.play_position_s = seconds;
        }
        true
    }

    /// Flip play/pause and keep an installed engine snapshot aligned so the
    /// next painted frame does not overwrite the intent before the binary
    /// consumes it.
    pub fn toggle_playing(&mut self) {
        self.playing = !self.playing;
        if let Some(snapshot) = self.playback_ui.as_mut() {
            snapshot.playing = self.playing;
        }
    }

    /// Seek relative to the active card's current position, clamped to its
    /// duration. Updates the installed snapshot for immediate feedback and
    /// queues a seek request for the binary.
    pub fn seek_by(&mut self, delta_s: f64) -> bool {
        if !delta_s.is_finite() {
            return false;
        }
        let Some(card) = self.feed.get(self.pager.nearest_index()).cloned() else {
            return false;
        };
        let card_duration = f64::from(card.duration_s.max(1));
        if let Some(snapshot) = self
            .playback_ui
            .as_mut()
            .filter(|snapshot| snapshot.item_id == card.id)
        {
            let duration = if snapshot.duration_s > 0.0 {
                snapshot.duration_s
            } else {
                card_duration
            };
            let target = (snapshot.position_s + delta_s).clamp(0.0, duration);
            snapshot.position_s = target;
            self.pending_seek_s = Some(target);
        } else {
            let target = (self.play_position_s + delta_s).clamp(0.0, card_duration);
            self.play_position_s = target;
            self.pending_seek_s = Some(target);
        }
        true
    }

    fn active_card(&self) -> Option<&FeedCard> {
        self.feed.get(self.pager.nearest_index())
    }

    fn toggle_like(&mut self) {
        let Some(card) = self.active_card().cloned() else {
            return;
        };
        let liked = !self.liked.contains(&card.id);
        self.set_liked_on(card, liked);
    }

    fn toggle_bookmark(&mut self) {
        let Some(card) = self.active_card().cloned() else {
            return;
        };
        let bookmarked = !self.bookmarked.contains(&card.id);
        self.set_bookmarked_on(card, bookmarked);
    }

    fn set_liked_on(&mut self, card: FeedCard, liked: bool) {
        if liked {
            self.liked.insert(card.id.clone());
        } else {
            self.liked.remove(&card.id);
        }
        for item in self
            .library_saved
            .iter_mut()
            .chain(self.library_liked.iter_mut())
            .chain(self.library_history.iter_mut())
        {
            if item.card.id == card.id {
                item.liked = liked;
            }
        }
        if !liked {
            self.library_liked.retain(|item| item.card.id != card.id);
        }
        let signed_in = self.signed_in;
        self.status_message = Some(match (self.language, signed_in, liked) {
            (Language::Vi, true, true) => "Đã thích (lưu cục bộ + đồng bộ máy chủ)".to_owned(),
            (Language::Vi, true, false) => "Đã bỏ thích (lưu cục bộ + đồng bộ máy chủ)".to_owned(),
            (Language::Vi, false, true) => "Đã thích (chỉ lưu trên thiết bị)".to_owned(),
            (Language::Vi, false, false) => "Đã bỏ thích (chỉ lưu trên thiết bị)".to_owned(),
            (Language::En, true, true) => "Liked (saved locally + synced to server)".to_owned(),
            (Language::En, true, false) => {
                "Like removed (saved locally + synced to server)".to_owned()
            }
            (Language::En, false, true) => "Liked (local only)".to_owned(),
            (Language::En, false, false) => "Like removed (local only)".to_owned(),
        });
        if signed_in {
            self.pending_social.push(SocialIntent::Like {
                aweme_id: card.id.clone(),
                liked,
            });
        }
        self.pending_library
            .push(LibraryIntent::SetLiked { card, liked });
    }

    fn set_bookmarked_on(&mut self, card: FeedCard, bookmarked: bool) {
        if bookmarked {
            self.bookmarked.insert(card.id.clone());
        } else {
            self.bookmarked.remove(&card.id);
        }
        for item in self
            .library_saved
            .iter_mut()
            .chain(self.library_liked.iter_mut())
            .chain(self.library_history.iter_mut())
        {
            if item.card.id == card.id {
                item.bookmarked = bookmarked;
            }
        }
        if !bookmarked {
            self.library_saved.retain(|item| item.card.id != card.id);
        }
        let signed_in = self.signed_in;
        self.status_message = Some(match (self.language, signed_in, bookmarked) {
            (Language::Vi, true, true) => "Đã lưu (lưu cục bộ + đồng bộ máy chủ)".to_owned(),
            (Language::Vi, true, false) => "Đã bỏ lưu (lưu cục bộ + đồng bộ máy chủ)".to_owned(),
            (Language::Vi, false, true) => "Đã lưu (chỉ lưu trên thiết bị)".to_owned(),
            (Language::Vi, false, false) => "Đã bỏ lưu (chỉ lưu trên thiết bị)".to_owned(),
            (Language::En, true, true) => "Saved (saved locally + synced to server)".to_owned(),
            (Language::En, true, false) => {
                "Save removed (saved locally + synced to server)".to_owned()
            }
            (Language::En, false, true) => "Saved (local only)".to_owned(),
            (Language::En, false, false) => "Save removed (local only)".to_owned(),
        });
        if signed_in {
            self.pending_social.push(SocialIntent::Bookmark {
                aweme_id: card.id.clone(),
                bookmarked,
            });
        }
        self.pending_library
            .push(LibraryIntent::SetBookmarked { card, bookmarked });
    }

    fn open_library_item(&mut self, card: &FeedCard) {
        if self.feed.iter().any(|feed_card| feed_card.id == card.id) {
            self.navigate(Route::Item(card.id.clone()));
        } else {
            self.status_message = Some(match self.language {
                Language::Vi => format!(
                    "Mục {} không có trong feed hiện tại; chỉ hiển thị thông tin đã lưu.",
                    card.id
                ),
                Language::En => format!(
                    "Item {} is not in the current feed; only the saved information is shown.",
                    card.id
                ),
            });
        }
    }

    fn ensure_video_frame(&mut self, context: &egui::Context, id: &str) -> bool {
        let Some(frame) = self.video_pending.remove(id) else {
            return false;
        };
        if frame.width == 0
            || frame.height == 0
            || frame
                .width
                .checked_mul(frame.height)
                .and_then(|n| n.checked_mul(4))
                != Some(frame.rgba.len())
        {
            return false;
        }
        let brand = self.theme.colours.accent_brand;
        if let Some(art) = self.video_frames.get_mut(id) {
            let image =
                egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
            art.texture.set(image, egui::TextureOptions::LINEAR);
            art.width = frame.width;
            art.height = frame.height;
            art.pts_ms = frame.pts_ms;
            let reseed = frame.pts_ms < art.accent_pts_ms
                || frame.pts_ms.saturating_sub(art.accent_pts_ms) >= VIDEO_ACCENT_INTERVAL_MS;
            if reseed {
                art.accent = color::accent_from_rgba(&frame.rgba, frame.width, frame.height, brand);
                art.accent_pts_ms = frame.pts_ms;
            }
        } else {
            let accent = color::accent_from_rgba(&frame.rgba, frame.width, frame.height, brand);
            let image =
                egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
            let texture =
                context.load_texture(format!("video-{id}"), image, egui::TextureOptions::LINEAR);
            self.video_frames.insert(
                id.to_owned(),
                VideoFrameArt {
                    texture,
                    width: frame.width,
                    height: frame.height,
                    pts_ms: frame.pts_ms,
                    accent,
                    accent_pts_ms: frame.pts_ms,
                },
            );
        }
        true
    }

    /// Consume the one-shot social search request for `query`.
    pub fn take_search_request(&mut self) -> Option<String> {
        self.search_requested.take()
    }

    /// Install the signed search results for `query` (ignored when the route
    /// query has already changed).
    pub fn set_search_results(
        &mut self,
        query: &str,
        cards: Vec<FeedCard>,
        users: Vec<SearchUserView>,
    ) {
        if self.search_for.as_deref() != Some(query) {
            return;
        }
        self.search_results = cards;
        self.search_users = users;
        self.search_loading = false;
        self.search_error = None;
    }

    /// Record why the signed search request for `query` failed.
    pub fn fail_search(&mut self, query: &str, message: impl Into<String>) {
        if self.search_for.as_deref() != Some(query) {
            return;
        }
        self.search_loading = false;
        self.search_error = Some(message.into());
    }

    /// Clear all signed search state (used on session transitions). The next
    /// draw of a non-empty search route queues a fresh signed request.
    pub fn reset_search(&mut self) {
        self.search_results.clear();
        self.search_users.clear();
        self.search_for = None;
        self.search_loading = false;
        self.search_error = None;
        self.search_requested = None;
    }

    /// Consume the one-shot comment request for an item id.
    pub fn take_comment_request(&mut self) -> Option<String> {
        self.comment_request.take()
    }

    /// Re-arm the signed search request for the current failed query.
    fn retry_search(&mut self, query: &str) {
        if self.search_for.as_deref() != Some(query) || query.is_empty() {
            return;
        }
        self.search_error = None;
        self.search_loading = true;
        self.search_requested = Some(query.to_owned());
    }

    /// Clear the active comment thread/request (used on session transitions).
    /// The next draw of an open drawer queues a fresh request.
    pub fn reset_comments(&mut self) {
        self.comment_thread = None;
        self.comments_error = None;
        self.comments_item = None;
        self.comments_loading = false;
        self.comment_request = None;
    }

    /// Re-arm the on-demand comment request for an item after a failure.
    fn retry_comments(&mut self, item_id: &str) {
        if item_id.trim().is_empty() {
            return;
        }
        self.comments_error = None;
        self.comments_loading = true;
        self.comment_request = Some(item_id.to_owned());
    }

    /// Install the read-only comment thread loaded for one item.
    pub fn set_comment_thread(&mut self, thread: CommentThread) {
        self.comments_error = None;
        self.comments_loading = false;
        self.comments_item = Some(thread.item_id.clone());
        self.comment_thread = Some(thread);
    }

    /// Record why the comment thread could not be loaded (gated, challenge,
    /// rate limit, or no connection). The drawer shows this honestly.
    pub fn set_comments_error(&mut self, message: impl Into<String>) {
        self.comments_loading = false;
        self.comments_error = Some(message.into());
    }

    /// Record a failure only when it belongs to the item currently shown.
    pub fn fail_comments_for(&mut self, item_id: &str, message: impl Into<String>) {
        if self.comments_item.as_deref() != Some(item_id) {
            return;
        }
        self.set_comments_error(message);
    }

    /// Install the public profile header.
    pub fn set_profile(&mut self, profile: ProfileView) {
        self.profile = Some(profile);
    }

    /// Install trending suggestions from the public suggest route.
    pub fn set_suggestions(&mut self, suggestions: Vec<SuggestionView>) {
        self.suggestions_error = None;
        self.suggestions = suggestions;
    }

    /// Record why suggestions could not be loaded.
    pub fn set_suggestions_error(&mut self, message: impl Into<String>) {
        self.suggestions_error = Some(message.into());
    }

    fn ambient_stamp(&self) -> f64 {
        0.0
    }

    fn state(&self, capability: Capability) -> CapabilityState {
        state_for(self.map.as_ref(), capability)
    }

    /// Draw one frame of the whole shell.
    pub fn ui(&mut self, ui: &mut Ui) {
        let theme_key = self.theme.key();
        if self.applied_theme != Some(theme_key) {
            self.applied_theme = Some(theme_key);
            let theme = self.theme.clone();
            ui.ctx().all_styles_mut(|style| theme.apply(style));
        }

        // The OS window is the source of truth for maximize/fullscreen state
        // (titlebar, shortcuts, snap, monitor changes), so sync it every frame
        // before shortcuts and controls act on it.
        ui.input(|i| {
            let viewport = i.viewport();
            if let Some(maximized) = viewport.maximized {
                self.maximized = maximized;
            }
            if let Some(fullscreen) = viewport.fullscreen {
                self.fullscreen = fullscreen;
            }
        });

        let now = ui.input(|i| i.time) * 1000.0;
        let dt = ui.input(|i| i.stable_dt);
        let was_settled = self.pager.is_settled();
        if !was_settled {
            self.pager.step(dt);
            ui.ctx().request_repaint();
        }
        if !was_settled
            && self.pager.is_settled()
            && let Some(started) = self.snap_started_ms.take()
        {
            let measured = (now - started).max(0.0) as f32;
            self.measured_settle_ms = Some(measured);
            self.status_message = Some(self.language.snap_measured(measured, self.theme.snap_ms()));
        }

        self.handle_shortcuts(ui, now);
        if !self.pager.is_settled() || self.ambient.is_animating(now) {
            ui.ctx().request_repaint();
        }

        self.budget = GlassBudget::new(self.theme.glass.max_panels);

        let screen = ui.ctx().content_rect();
        let effective_nav = self.nav.effective(screen.width());

        let mut header_events = Vec::new();
        egui::Panel::top("title_strip")
            .exact_size(52.0)
            .frame(egui::Frame::new())
            .show(ui, |ui| header_events = self.header_ui(ui));
        for event in header_events {
            self.apply_header_event(event);
        }

        egui::Panel::bottom("status_bar")
            .exact_size(28.0)
            .frame(egui::Frame::new())
            .show(ui, |ui| self.status_bar(ui, effective_nav));

        if effective_nav == NavMode::Hidden {
            egui::Panel::bottom("tab_bar")
                .exact_size(48.0)
                .frame(egui::Frame::new())
                .show(ui, |ui| self.tab_bar(ui));
        }

        if matches!(effective_nav, NavMode::Expanded | NavMode::Rail) {
            egui::Panel::left("nav_rail")
                .exact_size(effective_nav.width())
                .resizable(false)
                .frame(egui::Frame::new())
                .show(ui, |ui| self.nav_rail(ui, effective_nav));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(self.theme.colours.bg_base))
            .show(ui, |ui| {
                ui.set_clip_rect(ui.max_rect());
                match self.route.clone() {
                    Route::ForYou => self.feed_view(ui, now),
                    Route::Gallery => {
                        gallery::ui(ui, &self.theme, self.language, self.measured_settle_ms)
                    }
                    Route::Explore => self.explore_view(ui),
                    Route::Following => self.following_view(ui),
                    Route::Profile(handle) => self.profile_view(ui, &handle),
                    Route::Item(id) => self.item_view(ui, &id),
                    Route::Search(query) => self.search_view(ui, &query),
                    Route::Saved => self.saved_view(ui),
                    Route::Settings => self.settings_view(ui),
                    Route::Upload => self.upload_view(ui),
                    Route::NotFound => self.not_found_view(ui),
                }
            });

        self.resize_handles(ui, screen);
        self.shortcuts_overlay(ui);
        self.last_glass = (self.budget.used(), self.budget.fallbacks());
    }

    fn handle_shortcuts(&mut self, ui: &mut Ui, now: f64) {
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let keys = ui.input(|i| {
            let m = i.modifiers;
            let plain = !m.ctrl && !m.alt && !m.command && !m.mac_cmd;
            ShortcutPresses {
                help: plain
                    && (i.key_pressed(egui::Key::Questionmark)
                        || (m.shift && i.key_pressed(egui::Key::Slash))),
                alt_left: m.alt && i.key_pressed(egui::Key::ArrowLeft),
                alt_right: m.alt && i.key_pressed(egui::Key::ArrowRight),
                gallery: m.is_none() && i.key_pressed(egui::Key::G),
                search_focus: m.command && i.key_pressed(egui::Key::K),
                escape: i.key_pressed(egui::Key::Escape),
                space: plain && i.key_pressed(egui::Key::Space),
                left: plain && i.key_pressed(egui::Key::ArrowLeft),
                right: plain && i.key_pressed(egui::Key::ArrowRight),
                next: plain && (i.key_pressed(egui::Key::J) || i.key_pressed(egui::Key::ArrowDown)),
                previous: plain
                    && (i.key_pressed(egui::Key::K) || i.key_pressed(egui::Key::ArrowUp)),
                mute: plain && i.key_pressed(egui::Key::M),
                like: plain && i.key_pressed(egui::Key::L),
                comments: plain && i.key_pressed(egui::Key::C),
                hide: plain && i.key_pressed(egui::Key::H),
                fullscreen: plain && i.key_pressed(egui::Key::F),
            }
        });

        if self.shortcuts_open {
            if keys.help || keys.escape {
                self.shortcuts_open = false;
            }
            return;
        }
        if keys.help {
            self.shortcuts_open = true;
            return;
        }
        if keys.alt_left {
            self.back();
        }
        if keys.alt_right {
            self.forward();
        }
        if keys.gallery {
            self.navigate(Route::Gallery);
        }
        if keys.search_focus {
            let id = egui::Id::unique("shell-search");
            ui.ctx().memory_mut(|memory| memory.request_focus(id));
        }
        if keys.escape {
            self.comments_open = false;
            self.status_message = None;
        }
        if self.route != Route::ForYou || self.feed.is_empty() {
            return;
        }
        if keys.next && self.pager.advance(1, now) {
            self.snap_started_ms = Some(now);
        }
        if keys.previous && self.pager.advance(-1, now) {
            self.snap_started_ms = Some(now);
        }
        if keys.space {
            self.toggle_playing();
        }
        if keys.left {
            self.seek_by(-5.0);
        }
        if keys.right {
            self.seek_by(5.0);
        }
        if keys.mute {
            self.muted = !self.muted;
        }
        if keys.like {
            self.toggle_like();
        }
        if keys.comments {
            self.comments_open = !self.comments_open;
        }
        if keys.hide {
            self.hide_captions = !self.hide_captions;
        }
        if keys.fullscreen {
            self.toggle_fullscreen(ui.ctx());
        }
    }

    /// Toggle the OS maximize state. Maximizing is a no-op while fullscreen:
    /// the window manager owns the geometry there, and resize handles are off.
    fn toggle_maximized(&mut self, ctx: &egui::Context) {
        if self.fullscreen {
            return;
        }
        self.maximized = !self.maximized;
        ctx.send_viewport_cmd(ViewportCommand::Maximized(self.maximized));
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
    }

    /// Edge and corner resize handles for the borderless window. They sit in
    /// the outer few pixels so header controls keep their hit targets, and
    /// they are disabled while maximized or fullscreen.
    fn resize_handles(&mut self, ui: &mut Ui, screen: Rect) {
        if self.maximized || self.fullscreen {
            return;
        }
        const EDGE: f32 = 5.0;
        const CORNER: f32 = 14.0;
        use egui::CursorIcon;
        use egui::viewport::ResizeDirection as Direction;

        // Edges first, corners second: the later interaction wins the overlap.
        let handles = [
            (
                "window-resize-north",
                Rect::from_min_max(screen.min, egui::pos2(screen.right(), screen.top() + EDGE)),
                Direction::North,
                CursorIcon::ResizeVertical,
            ),
            (
                "window-resize-south",
                Rect::from_min_max(
                    egui::pos2(screen.left(), screen.bottom() - EDGE),
                    screen.max,
                ),
                Direction::South,
                CursorIcon::ResizeVertical,
            ),
            (
                "window-resize-west",
                Rect::from_min_max(
                    screen.min,
                    egui::pos2(screen.left() + EDGE, screen.bottom()),
                ),
                Direction::West,
                CursorIcon::ResizeHorizontal,
            ),
            (
                "window-resize-east",
                Rect::from_min_max(egui::pos2(screen.right() - EDGE, screen.top()), screen.max),
                Direction::East,
                CursorIcon::ResizeHorizontal,
            ),
            (
                "window-resize-north-west",
                Rect::from_min_max(
                    screen.min,
                    egui::pos2(screen.left() + CORNER, screen.top() + CORNER),
                ),
                Direction::NorthWest,
                CursorIcon::ResizeNwSe,
            ),
            (
                "window-resize-north-east",
                Rect::from_min_max(
                    egui::pos2(screen.right() - CORNER, screen.top()),
                    egui::pos2(screen.right(), screen.top() + CORNER),
                ),
                Direction::NorthEast,
                CursorIcon::ResizeNeSw,
            ),
            (
                "window-resize-south-west",
                Rect::from_min_max(
                    egui::pos2(screen.left(), screen.bottom() - CORNER),
                    egui::pos2(screen.left() + CORNER, screen.bottom()),
                ),
                Direction::SouthWest,
                CursorIcon::ResizeNeSw,
            ),
            (
                "window-resize-south-east",
                Rect::from_min_max(
                    egui::pos2(screen.right() - CORNER, screen.bottom() - CORNER),
                    screen.max,
                ),
                Direction::SouthEast,
                CursorIcon::ResizeNwSe,
            ),
        ];
        for (id, rect, direction, cursor) in handles {
            let response = ui.interact(rect, ui.make_persistent_id(id), Sense::drag());
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(cursor);
            }
            if response.drag_started() {
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::BeginResize(direction));
            }
        }
    }

    fn tint_alpha(&self, alpha: u8) -> Color32 {
        let c = self.theme.colours.bg_elevated;
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
    }

    fn current_blur(&self) -> Option<egui::TextureHandle> {
        let card = self.feed.get(self.pager.nearest_index())?;
        self.art.get(&card.id).map(|art| art.blur.clone())
    }

    fn ensure_art(&mut self, context: &egui::Context, index: usize) -> Option<Color32> {
        let card = self.feed.get(index)?;
        let id = card.id.clone();
        if let Some(art) = self.art.get(&id) {
            return Some(art.accent);
        }
        let poster = self
            .posters
            .get(&id)
            .cloned()
            .unwrap_or_else(|| poster::placeholder(&id, 360, 640));
        let accent = poster.accent;
        let poster_texture = context.load_texture(
            format!("poster-{id}"),
            poster.image(),
            egui::TextureOptions::LINEAR,
        );
        let blurred = glass::preblur(
            &poster,
            self.theme.glass.downsample,
            self.theme.glass.passes,
            self.theme.glass.radius,
        );
        let blur_texture = blurred.texture(context, format!("blur-{id}"));
        self.art.insert(
            id,
            CardArt {
                poster: poster_texture,
                blur: blur_texture,
                accent,
            },
        );
        Some(accent)
    }

    fn paint_panel(&mut self, ui: &Ui, rect: Rect, corner: u8) -> bool {
        let texture = self.current_blur();
        let glass_on = self.theme.glass.enabled;
        let tint = self.tint_alpha(self.theme.glass.tint_alpha);
        let solid = color::mix(
            self.theme.colours.bg_elevated,
            self.theme.colours.bg_base,
            0.25,
        );
        if glass_on && texture.is_some() && self.budget.try_blur() {
            let uv = glass::uv_for_panel(rect, ui.ctx().content_rect());
            if let Some(texture) = texture {
                glass::paint_blurred(ui.painter(), rect, corner, &texture, uv, tint);
            }
            true
        } else {
            self.budget.decline();
            glass::paint_solid(ui.painter(), rect, corner, solid);
            false
        }
    }

    /// Draw the header and return the intents it raised.
    ///
    /// Three zones: brand and history on the left, a 40 px search field centred
    /// on the window, and the icon row + sign-in + window controls on the
    /// right. The background is untouched: it still comes from the same glass
    /// panel as Phase 1 (`paint_panel`); only the contents changed.
    fn header_ui(&mut self, ui: &mut Ui) -> Vec<HeaderEvent> {
        let mut events = Vec::new();
        let theme = self.theme.clone();
        let l = self.language;
        let rect = ui.max_rect();
        self.paint_panel(ui, rect, 0);

        // Drag the custom title strip (double-click toggles maximize). Done
        // first so controls sit on top.
        let drag = ui.interact(
            rect,
            ui.scope_id().with("title-drag"),
            Sense::click_and_drag(),
        );
        if drag.double_clicked() {
            self.toggle_maximized(ui.ctx());
        } else if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let inner = Rect::from_min_max(
            rect.min + Vec2::new(16.0, 0.0),
            rect.max - Vec2::new(12.0, 0.0),
        );
        let search_width = (rect.width() * 0.40).clamp(240.0, 600.0);
        let search_rect = Rect::from_center_size(
            egui::pos2(rect.center().x, rect.center().y),
            Vec2::new(search_width, 40.0),
        );
        let gap = 12.0;
        let left_rect = Rect::from_min_max(
            inner.min,
            egui::pos2((search_rect.left() - gap).max(inner.left()), inner.max.y),
        );
        let right_rect = Rect::from_min_max(
            egui::pos2((search_rect.right() + gap).min(inner.right()), inner.min.y),
            inner.max,
        );

        // Left: brand mark, name and history.
        if self.brand_icon.is_none() {
            self.brand_icon = brand_icon_image().map(|image| {
                ui.ctx()
                    .load_texture("brand-icon", image, egui::TextureOptions::LINEAR)
            });
        }
        let brand_icon = self.brand_icon.clone();
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(left_rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_clip_rect(left_rect);
                let (mark, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                if let Some(icon) = &brand_icon {
                    ui.painter().image(
                        icon.id(),
                        mark,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    ui.painter().rect_filled(
                        mark,
                        egui::CornerRadius::same(7),
                        theme.colours.accent_brand,
                    );
                    ui.painter().line_segment(
                        [
                            mark.left_bottom() + Vec2::new(6.0, -6.0),
                            mark.right_top() + Vec2::new(-6.0, 6.0),
                        ],
                        Stroke::new(2.2, theme.colours.accent_secondary),
                    );
                }
                ui.add_space(9.0);
                ui.label(
                    RichText::new("TikTok")
                        .font(crate::theme::bold(16.0))
                        .color(theme.colours.text_primary),
                );
                ui.add_space(12.0);
                if widgets::icon_button(
                    ui,
                    &theme,
                    widgets::Icon::ChevronLeft,
                    l.pick("Quay lại (Alt+Trái)", "Back (Alt+Left)"),
                )
                .clicked()
                {
                    self.back();
                }
                if widgets::icon_button(
                    ui,
                    &theme,
                    widgets::Icon::ChevronRight,
                    l.pick("Tiến tới (Alt+Phải)", "Forward (Alt+Right)"),
                )
                .clicked()
                {
                    self.forward();
                }
            },
        );

        // Centre: a 40 px field with a leading glyph, the hint, and a trailing
        // divider + "Tìm kiếm" button. The field keeps the `shell-search` id so
        // Ctrl+K still lands in it.
        let field_bg = color::mix(
            theme.colours.bg_elevated,
            theme.colours.text_primary,
            if theme.mode.is_dark() { 0.02 } else { 0.01 },
        );
        let field_stroke = Stroke::new(1.0, color::mix(field_bg, theme.colours.text_primary, 0.12));
        ui.painter().rect(
            search_rect,
            egui::CornerRadius::same(8),
            field_bg,
            field_stroke,
            egui::StrokeKind::Inside,
        );

        let submit_font = crate::theme::semibold(14.0);
        let submit_label = l.pick("Tìm kiếm", "Search");
        let submit_text_width = ui.ctx().fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(
                    submit_label.to_owned(),
                    submit_font.clone(),
                    theme.colours.text_primary,
                )
                .size()
                .x
        });
        let submit_width = 10.0 + 16.0 + 6.0 + submit_text_width + 10.0;
        let submit_rect = Rect::from_min_max(
            egui::pos2(search_rect.right() - submit_width, search_rect.top()),
            search_rect.max,
        );
        let divider_rect = Rect::from_center_size(
            egui::pos2(submit_rect.left() - 7.0, search_rect.center().y),
            Vec2::new(1.0, 20.0),
        );
        let field_rect = Rect::from_min_max(
            egui::pos2(search_rect.left() + 34.0, search_rect.top()),
            egui::pos2(divider_rect.left() - 7.0, search_rect.bottom()),
        );

        // The leading magnifier is drawn, not part of the TextEdit.
        widgets::paint_icon(
            ui.painter(),
            Rect::from_center_size(
                egui::pos2(search_rect.left() + 20.0, search_rect.center().y),
                Vec2::splat(16.0),
            ),
            widgets::Icon::Search,
            theme.colours.text_secondary,
        );

        // The hint comes from `weak_text_color`; raising its alpha in this scope
        // keeps it at AA against the near-white field.
        ui.visuals_mut().weak_text_alpha = 0.9;
        let search = egui::TextEdit::singleline(&mut self.search_query)
            .id(egui::Id::unique("shell-search"))
            .hint_text(l.pick(
                "Tìm kiếm nội dung bạn quan tâm",
                "Search for content you care about",
            ))
            .align(Align2::LEFT_CENTER)
            .margin(egui::Margin::symmetric(10, 0))
            .desired_width(field_rect.width())
            .font(egui::TextStyle::Body)
            .frame(egui::Frame::NONE);
        let field = ui.put(field_rect, search);
        widgets::focus_ring(ui, &theme, &field);
        field.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::TextInput, true, l.pick("Tìm kiếm", "Search"))
        });
        let mut submitted = field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

        let submit = ui.interact(
            submit_rect,
            egui::Id::unique("shell-search-submit"),
            Sense::click(),
        );
        if submit.hovered() {
            // Darken the whole field a touch, as requested.
            ui.painter().rect_filled(
                search_rect,
                egui::CornerRadius::same(8),
                Color32::from_black_alpha(if theme.mode.is_dark() { 22 } else { 10 }),
            );
            ui.painter().rect(
                search_rect,
                egui::CornerRadius::same(8),
                Color32::TRANSPARENT,
                field_stroke,
                egui::StrokeKind::Inside,
            );
        }
        ui.painter().rect_filled(
            divider_rect,
            0,
            Color32::from_rgba_unmultiplied(
                theme.colours.text_tertiary.r(),
                theme.colours.text_tertiary.g(),
                theme.colours.text_tertiary.b(),
                70,
            ),
        );
        widgets::paint_icon(
            ui.painter(),
            Rect::from_center_size(
                egui::pos2(submit_rect.left() + 18.0, submit_rect.center().y),
                Vec2::splat(16.0),
            ),
            widgets::Icon::Search,
            theme.colours.text_primary,
        );
        ui.painter().text(
            egui::pos2(submit_rect.left() + 32.0, submit_rect.center().y),
            Align2::LEFT_CENTER,
            submit_label,
            submit_font,
            theme.colours.text_primary,
        );
        widgets::focus_ring(ui, &theme, &submit);
        submit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, submit_label));
        if submit.clicked() {
            submitted = true;
        }
        if submitted {
            events.push(HeaderEvent::Search(self.search_query.trim().to_owned()));
        }

        // Right: window controls, overflow menu, sign-in, then the icon row.
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(right_rect)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.set_clip_rect(right_rect);
                if widgets::icon_button(ui, &theme, widgets::Icon::Close, l.pick("Đóng", "Close"))
                    .clicked()
                {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
                let (maximize_icon, maximize_tip) = if self.maximized {
                    (widgets::Icon::Restore, l.pick("Khôi phục", "Restore"))
                } else {
                    (widgets::Icon::Maximize, l.pick("Phóng to", "Maximize"))
                };
                if widgets::icon_button(ui, &theme, maximize_icon, maximize_tip).clicked() {
                    self.toggle_maximized(ui.ctx());
                }
                if widgets::icon_button(
                    ui,
                    &theme,
                    widgets::Icon::Minimize,
                    l.pick("Thu nhỏ", "Minimize"),
                )
                .clicked()
                {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
                }

                ui.add_space(4.0);
                let more = widgets::icon_button(
                    ui,
                    &theme,
                    widgets::Icon::More,
                    l.pick("Tuỳ chọn khác", "More"),
                );
                let motion_label = l.motion(theme.reduced_motion);
                egui::Popup::menu(&more).gap(6.0).show(|ui| {
                    ui.set_min_width(200.0);
                    if ui
                        .button(format!(
                            "{}: {}",
                            l.pick("Điều hướng", "Navigation"),
                            self.nav.label()
                        ))
                        .clicked()
                    {
                        self.nav = self.nav.next();
                    }
                    if ui
                        .button(format!(
                            "{}: {}",
                            l.pick("Giao diện", "Theme"),
                            l.theme_name(theme.mode.is_dark())
                        ))
                        .clicked()
                    {
                        self.toggle_theme();
                    }
                    if ui
                        .button(format!(
                            "{}: {}",
                            l.pick("Ngôn ngữ", "Language"),
                            l.display_name()
                        ))
                        .clicked()
                    {
                        self.toggle_language();
                    }
                    if ui.button(motion_label).clicked() {
                        self.set_reduced_motion(!theme.reduced_motion);
                    }
                    let mut glass = theme.glass.enabled;
                    if ui
                        .checkbox(&mut glass, l.pick("Hiệu ứng kính", "Glass panels"))
                        .changed()
                    {
                        self.set_glass_enabled(glass);
                    }
                    ui.add_space(4.0);
                    if ui
                        .button(l.pick("Thư viện token", "Token gallery"))
                        .clicked()
                    {
                        self.navigate(Route::Gallery);
                    }
                    if ui.button(l.pick("Cài đặt", "Settings")).clicked() {
                        self.navigate(Route::Settings);
                    }
                });

                ui.add_space(6.0);
                let (login_label, login_tip, login_event) = if self.signed_in {
                    (
                        l.pick("Đăng xuất", "Log out"),
                        l.pick(
                            "Đăng xuất và xóa cookie phiên đã lưu khỏi thiết bị",
                            "Log out and remove the persisted session cookies from this device",
                        ),
                        HeaderEvent::Logout,
                    )
                } else {
                    (
                        l.pick("Đăng nhập", "Log in"),
                        l.pick(
                            "Mở cửa sổ đăng nhập TikTok riêng tư",
                            "Open the isolated TikTok sign-in window",
                        ),
                        HeaderEvent::Login,
                    )
                };
                if widgets::login_button(ui, &theme, login_label, login_tip).clicked() {
                    events.push(login_event);
                }

                ui.add_space(8.0);
                let available = ui.available_width().max(0.0);
                let label_font = crate::theme::medium(10.0);
                let label_widths: Vec<f32> = HeaderAction::ALL
                    .iter()
                    .map(|action| {
                        let text = action.label(l);
                        let width = ui.ctx().fonts_mut(|fonts| {
                            fonts
                                .layout_no_wrap(
                                    text.to_owned(),
                                    label_font.clone(),
                                    theme.colours.text_secondary,
                                )
                                .size()
                                .x
                        });
                        (width + 4.0).clamp(40.0, 84.0)
                    })
                    .collect();
                let labelled_width =
                    label_widths.iter().sum::<f32>() + 8.0 * (HeaderAction::ALL.len() as f32 - 1.0);
                // Labels only when every icon fits with its label; otherwise the
                // compact form. Narrow windows drop low-priority icons instead
                // of clipping them into the search field.
                let labelled = rect.width() >= 1100.0 && labelled_width <= available;
                let mut chosen: Vec<HeaderAction> = Vec::new();
                if labelled {
                    chosen.extend(HeaderAction::ALL);
                } else {
                    let mut used = 0.0;
                    for action in HeaderAction::PRIORITY {
                        let step = if chosen.is_empty() { 40.0 } else { 48.0 };
                        if used + step <= available {
                            used += step;
                            chosen.push(action);
                        }
                    }
                    chosen.sort_by_key(|action| {
                        HeaderAction::ALL
                            .iter()
                            .position(|candidate| candidate == action)
                            .unwrap_or(0)
                    });
                }
                // The scope lays out right-to-left, so add in reverse display
                // order and the row still reads left to right.
                for action in chosen.iter().rev() {
                    let response = widgets::icon_label_button(
                        ui,
                        &theme,
                        action.icon(),
                        labelled.then(|| action.label(l)),
                        action.badge(),
                    );
                    if response.clicked() {
                        events.push(if *action == HeaderAction::Upload {
                            HeaderEvent::Upload
                        } else {
                            HeaderEvent::Gated(*action)
                        });
                    }
                    response.on_hover_text(action.label(l));
                }
            },
        );

        events
    }

    /// Apply one header intent after the panel closure has finished.
    fn apply_header_event(&mut self, event: HeaderEvent) {
        match event {
            HeaderEvent::Search(query) => {
                self.search_query = query.clone();
                self.navigate(Route::Search(query));
            }
            HeaderEvent::Login => self.request_login(),
            HeaderEvent::Logout => {
                if self.signed_in {
                    self.logout_requested = true;
                }
            }
            HeaderEvent::Upload => self.navigate(Route::Upload),
            HeaderEvent::Gated(action) => {
                let language = self.language;
                let label = action.label(language);
                self.status_message = Some(match language {
                    Language::Vi => format!("{label} chưa khả dụng trong bản này"),
                    Language::En => format!("{label} is not available in this build"),
                });
            }
        }
    }
    fn nav_rail(&mut self, ui: &mut Ui, mode: NavMode) {
        let theme = self.theme.clone();
        let l = self.language;
        let rect = ui.max_rect();
        // No divider: the rail sits on the page background and its rounded
        // selection pill does the grouping.
        ui.painter().rect_filled(rect, 0, theme.colours.bg_base);
        let expanded = mode == NavMode::Expanded;
        let pad = 12.0;
        let inner = Rect::from_min_max(
            rect.min + Vec2::new(pad, 10.0),
            rect.max - Vec2::new(pad, 8.0),
        );

        let section = |ui: &mut Ui, text: &str| {
            ui.add_space(12.0);
            ui.label(
                RichText::new(text)
                    .font(crate::theme::semibold(10.0))
                    .color(theme.colours.text_tertiary),
            );
            ui.add_space(5.0);
        };

        ui.scope_builder(
            UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_clip_rect(inner);
                if expanded {
                    section(ui, l.pick("KHÁM PHÁ", "BROWSE"));
                } else {
                    ui.add_space(10.0);
                }

                let browse = [
                    (
                        widgets::Icon::Home,
                        l.pick("Dành cho bạn", "For You"),
                        Route::ForYou,
                        Capability::FeedSample,
                    ),
                    (
                        widgets::Icon::Compass,
                        l.pick("Khám phá", "Explore"),
                        Route::Explore,
                        Capability::ItemDetail,
                    ),
                    (
                        widgets::Icon::Users,
                        l.pick("Đang theo dõi", "Following"),
                        Route::Following,
                        Capability::FollowingFeed,
                    ),
                    (
                        widgets::Icon::Search,
                        l.pick("Tìm kiếm", "Search"),
                        Route::Search(String::new()),
                        Capability::SearchResults,
                    ),
                ];
                for (icon, label, route, capability) in browse {
                    let active =
                        std::mem::discriminant(&self.route) == std::mem::discriminant(&route);
                    let response =
                        widgets::nav_button(ui, &theme, Some(icon), label, active, expanded);
                    if response.clicked() {
                        self.navigate(route);
                    }
                    let state = self.state(capability);
                    if !state.is_enabled() && expanded {
                        // A 12 px lock in the weak text colour replaces the old
                        // ⊘ overlay. The row itself stays navigable so the
                        // designed gated panel can be reviewed.
                        let weak = ui.visuals().weak_text_color();
                        widgets::paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                response.rect.right_center() - Vec2::new(18.0, 0.0),
                                Vec2::splat(12.0),
                            ),
                            widgets::Icon::Locked,
                            weak,
                        );
                    }
                    ui.add_space(2.0);
                }

                if expanded {
                    section(ui, l.pick("CỦA BẠN", "YOUR SPACE"));
                } else {
                    ui.add_space(20.0);
                }

                let space = [
                    (
                        widgets::Icon::Grid,
                        l.pick("Thư viện", "Gallery"),
                        Route::Gallery,
                        Capability::Navigation,
                    ),
                    (
                        widgets::Icon::Bookmark,
                        l.pick("Đã lưu / Lịch sử", "Saved / History"),
                        Route::Saved,
                        Capability::Navigation,
                    ),
                    (
                        widgets::Icon::Person,
                        l.pick("Hồ sơ", "Profile"),
                        Route::Profile("tiktok".to_owned()),
                        Capability::ProfileMetadata,
                    ),
                    (
                        widgets::Icon::Gear,
                        l.pick("Cài đặt", "Settings"),
                        Route::Settings,
                        Capability::Navigation,
                    ),
                ];
                for (icon, label, route, capability) in space {
                    let active =
                        std::mem::discriminant(&self.route) == std::mem::discriminant(&route);
                    let response =
                        widgets::nav_button(ui, &theme, Some(icon), label, active, expanded);
                    if response.clicked() {
                        self.navigate(route);
                    }
                    let state = self.state(capability);
                    if !state.is_enabled() && expanded {
                        let weak = ui.visuals().weak_text_color();
                        widgets::paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                response.rect.right_center() - Vec2::new(18.0, 0.0),
                                Vec2::splat(12.0),
                            ),
                            widgets::Icon::Locked,
                            weak,
                        );
                    }
                    ui.add_space(2.0);
                }

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.add_space(4.0);
                    if expanded {
                        let version = match l {
                            Language::Vi => {
                                format!("v{} · giai đoạn 8", self.environment.version)
                            }
                            Language::En => format!("v{} · phase 8", self.environment.version),
                        };
                        let session = if self.signed_in {
                            l.pick("Đã đăng nhập", "Signed in")
                        } else {
                            l.pick("Phiên ẩn danh", "Anonymous session")
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(session)
                                    .size(12.0)
                                    .color(theme.colours.text_secondary),
                            )
                            .truncate(),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(version)
                                    .size(12.0)
                                    .color(theme.colours.text_secondary),
                            )
                            .truncate(),
                        );
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(if self.signed_in {
                                    l.pick("Đã ĐN", "Signed")
                                } else {
                                    l.pick("Ẩn danh", "Anon")
                                })
                                .size(12.0)
                                .color(theme.colours.text_secondary),
                            )
                            .truncate(),
                        );
                    }
                    ui.add_space(8.0);
                });
            },
        );
    }

    fn status_bar(&mut self, ui: &mut Ui, nav: NavMode) {
        let theme = self.theme.clone();
        let l = self.language;
        let debug = cfg!(debug_assertions) || self.show_debug;
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0, theme.colours.bg_base);
        ui.add_space(4.0);
        let separator = |ui: &mut Ui| {
            ui.label(
                RichText::new("·")
                    .size(12.0)
                    .color(theme.colours.text_tertiary),
            );
        };
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if debug {
                let tone = widgets::state_colour(&theme, self.feed_state);
                widgets::dot(ui, tone);
            }
            ui.label(
                RichText::new(self.route.path())
                    .size(12.0)
                    .color(theme.colours.text_secondary),
            );
            if debug {
                separator(ui);
                ui.label(
                    RichText::new(l.items(self.feed.len()))
                        .size(12.0)
                        .color(theme.colours.text_secondary),
                );
                separator(ui);
                ui.label(
                    RichText::new(format!("{} {}", l.pick("điều hướng", "nav"), nav.label()))
                        .size(12.0)
                        .color(theme.colours.text_secondary),
                );
                separator(ui);
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        l.pick("giao diện", "theme"),
                        l.theme_name(theme.mode.is_dark())
                    ))
                    .size(12.0)
                    .color(theme.colours.text_secondary),
                );
                separator(ui);
                ui.label(
                    RichText::new(l.glass_status(
                        self.last_glass.0,
                        theme.glass.max_panels,
                        self.last_glass.1,
                    ))
                    .size(12.0)
                    .color(theme.colours.text_secondary),
                );
                separator(ui);
                ui.label(
                    RichText::new(l.motion(theme.reduced_motion))
                        .size(12.0)
                        .color(theme.colours.text_secondary),
                );
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(
                    RichText::new(match l {
                        Language::Vi => {
                            format!("v{} · giai đoạn 8", self.environment.version)
                        }
                        Language::En => format!("v{} · phase 8", self.environment.version),
                    })
                    .size(12.0)
                    .color(theme.colours.text_secondary),
                );
                if debug {
                    if let Some(message) = &self.status_message {
                        ui.label(
                            RichText::new(message)
                                .size(12.0)
                                .color(theme.colours.accent_secondary),
                        );
                    } else {
                        ui.label(
                            RichText::new(l.pick(
                                "Tab chọn · Enter kích hoạt",
                                "Tab focuses · Enter activates",
                            ))
                            .size(12.0)
                            .color(theme.colours.text_secondary),
                        );
                    }
                }
            });
        });
    }

    fn tab_bar(&mut self, ui: &mut Ui) {
        let theme = self.theme.clone();
        let l = self.language;
        let rect = ui.max_rect();
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius {
                nw: theme.radii.lg,
                ne: theme.radii.lg,
                sw: 0,
                se: 0,
            },
            theme.colours.bg_elevated,
        );
        ui.horizontal_centered(|ui| {
            for (icon, label, route) in [
                (
                    widgets::Icon::Home,
                    l.pick("Dành cho bạn", "For You"),
                    Route::ForYou,
                ),
                (
                    widgets::Icon::Search,
                    l.pick("Tìm kiếm", "Search"),
                    Route::Search(String::new()),
                ),
                (
                    widgets::Icon::Grid,
                    l.pick("Thư viện", "Gallery"),
                    Route::Gallery,
                ),
                (
                    widgets::Icon::Person,
                    l.pick("Hồ sơ", "Profile"),
                    Route::Profile("tiktok".to_owned()),
                ),
                (
                    widgets::Icon::Gear,
                    l.pick("Cài đặt", "Settings"),
                    Route::Settings,
                ),
            ] {
                let active = std::mem::discriminant(&self.route) == std::mem::discriminant(&route);
                if widgets::nav_button(ui, &theme, Some(icon), label, active, true).clicked() {
                    self.navigate(route);
                }
            }
        });
    }

    /// The theater stage.
    ///
    /// The whole viewport is the player: the extracted dominant colour washes a
    /// full-bleed blurred backdrop, the poster is `contain`-fitted in the
    /// middle, and the caption, action rail and 44 px control bar sit on top.
    fn feed_view(&mut self, ui: &mut Ui, now: f64) {
        let theme = self.theme.clone();
        let l = self.language;
        let rect = ui.max_rect();

        let scrolling = ui
            .ctx()
            .pointer_hover_pos()
            .is_some_and(|point| rect.contains(point))
            && !ui.ctx().egui_wants_keyboard_input();
        if scrolling {
            let delta = ui.input(|i| -i.smooth_scroll_delta.y);
            if delta != 0.0 && self.pager.wheel(delta, now) {
                self.snap_started_ms = Some(now);
            }
        }

        if self.feed.is_empty() {
            ui.add_space(theme.space.s6);
            if let Some(error) = self.feed_error.as_deref() {
                widgets::empty_state(
                    ui,
                    &theme,
                    l.pick("Không tải được feed", "Could not load the feed"),
                    error,
                );
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Hãy kiểm tra kết nối mạng rồi mở lại ứng dụng, hoặc chạy với --offline để đọc fixture đã lưu.",
                        "Check your network connection and reopen the app, or run with --offline to read saved fixtures.",
                    ),
                );
                return;
            }
            widgets::empty_state(
                ui,
                &theme,
                l.pick("Không có feed trong bản này", "No feed in this build"),
                l.pick(
                    "Pipeline fixture không trả về mục nào. Hãy nạp tests/fixtures/web/foryou.body.txt.",
                    "The fixture pipeline returned no items. Load tests/fixtures/web/foryou.body.txt.",
                ),
            );
            widgets::capability_panel(
                ui,
                &theme,
                l,
                self.feed_state,
                l.pick("Dành cho bạn", "For You"),
                l.pick(
                    "Chưa nạp được feed trực tuyến hay fixture. Hãy kiểm tra kết nối hoặc dùng --offline.",
                    "No live or fixture feed was loaded. Check the network or use --offline.",
                ),
            );
            return;
        }

        let index = self.pager.nearest_index();
        // Prefetch trigger: crossing the halfway point of the loaded feed
        // raises one background load-more request so the next page is already
        // in hand before the viewer reaches the last card. Small feeds still
        // wait for their final card, and failures or exhaustion suppress the
        // trigger so a WAF challenge or fixed fixture is never hammered.
        let trigger_index = (self.feed.len() / 2).max(2).min(self.feed.len());
        let at_prefetch = index + 1 >= trigger_index;
        if at_prefetch
            && !self.feed_loading_more
            && !self.feed_more_requested
            && !self.feed_more_exhausted
            && self.feed_more_error.is_none()
        {
            self.feed_more_requested = true;
        }
        if !at_prefetch && !self.feed_loading_more {
            self.feed_more_error = None;
        }
        if self.feed_loading_more || self.feed_more_requested {
            ui.ctx().request_repaint_after(BACKGROUND_POLL);
        }
        let active_id = self.feed[index].id.clone();
        let mut accent = None;
        for neighbour in [
            index.saturating_sub(1),
            index,
            (index + 1).min(self.feed.len() - 1),
        ] {
            accent = self.ensure_art(ui.ctx(), neighbour).or(accent);
            if let Some(id) = self.feed.get(neighbour).map(|card| card.id.clone())
                && self.video_pending.contains_key(&id)
            {
                self.ensure_video_frame(ui.ctx(), &id);
            }
        }
        // A decoded frame's accent takes precedence over the poster accent
        // once video is flowing for the active item.
        if let Some(frame) = self.video_frames.get(&active_id) {
            accent = Some(frame.accent);
        }
        if let Some(accent) = accent {
            if theme.reduced_motion {
                self.ambient.jump(accent, now);
            } else {
                self.ambient.retarget(accent, now);
            }
        }

        // Keep only the active window's decoded art/posters/textures resident.
        let keep_from = index.saturating_sub(CACHE_WINDOW_RADIUS);
        let keep_to = (index + CACHE_WINDOW_RADIUS).min(self.feed.len() - 1);
        let keep: HashSet<&str> = self.feed[keep_from..=keep_to]
            .iter()
            .map(|card| card.id.as_str())
            .collect();
        self.art.retain(|id, _| keep.contains(id.as_str()));
        self.posters.retain(|id, _| keep.contains(id.as_str()));
        self.video_pending
            .retain(|id, _| keep.contains(id.as_str()));
        self.video_frames.retain(|id, _| keep.contains(id.as_str()));

        let card = self.feed[index].clone();
        if self.last_viewed_item.as_deref() != Some(card.id.as_str()) {
            self.last_viewed_item = Some(card.id.clone());
            self.pending_library
                .push(LibraryIntent::Viewed(card.clone()));
        }
        if self.play_index != index {
            self.play_index = index;
            self.play_position_s = 0.0;
        }
        let card_duration = f64::from(card.duration_s.max(1));
        let external = self
            .playback_ui
            .clone()
            .filter(|snapshot| snapshot.item_id == card.id);
        let mut add_fixture_repaint = false;
        let (duration, position, playing, ended) = if let Some(snapshot) = &external {
            let duration = if snapshot.duration_s > 0.0 {
                snapshot.duration_s
            } else {
                card_duration
            };
            let position = snapshot.position_s.clamp(0.0, duration);
            // The engine is authoritative when installed. Keep the control
            // bar's intent aligned so play/pause clicks round-trip cleanly.
            self.playing = snapshot.playing;
            (duration, position, snapshot.playing, snapshot.ended)
        } else {
            if self.playing {
                self.play_position_s +=
                    f64::from(ui.input(|i| i.stable_dt)) * f64::from(self.speed);
                if self.play_position_s >= card_duration {
                    if self.auto_advance && self.pager.advance(1, now) {
                        self.snap_started_ms = Some(now);
                        self.play_position_s = 0.0;
                    } else {
                        self.play_position_s %= card_duration;
                    }
                }
                add_fixture_repaint = true;
            }
            (
                card_duration,
                self.play_position_s.clamp(0.0, card_duration),
                self.playing,
                false,
            )
        };
        if let Some(snapshot) = &external {
            if ended && self.auto_advance && self.pager.advance(1, now) {
                self.snap_started_ms = Some(now);
                // The next item auto-plays; the binary rebuilds the engine for
                // it on the following frame.
                self.playing = true;
            }
            if snapshot.playing || snapshot.preview_pending || (ended && self.auto_advance) {
                ui.ctx().request_repaint();
            } else if snapshot.background_pending {
                ui.ctx().request_repaint_after(BACKGROUND_POLL);
            }
        } else if add_fixture_repaint {
            ui.ctx().request_repaint();
        }
        let waiting_for_frame = external.as_ref().is_some_and(|snapshot| snapshot.buffering)
            && !self.video_frames.contains_key(&card.id);

        // Page background, then the stage inset by 10 px.
        ui.painter().rect_filled(rect, 0, theme.colours.bg_base);
        let stage = rect.shrink(10.0);
        let stage_radius = 12_u8;
        let stage_corner = egui::CornerRadius::same(stage_radius);

        // Ambient backdrop: the extracted colour wash, the pre-blurred poster
        // stretched over the whole stage, then a colour tint and a light scrim.
        let tint = self.ambient.sample(now);
        let wash = color::mix(theme.colours.bg_base, tint, 0.5);
        ui.painter().rect_filled(stage, stage_corner, wash);
        if let Some(blur) = self.current_blur() {
            egui::Image::new(egui::load::SizedTexture::new(
                blur.id(),
                blur.resolution_vec2(),
            ))
            .fit_to_exact_size(stage.size())
            .corner_radius(stage_radius)
            .paint_at(ui, stage);
            ui.painter().rect_filled(
                stage,
                stage_corner,
                Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 64),
            );
        }
        ui.painter()
            .rect_filled(stage, stage_corner, Color32::from_black_alpha(48));

        let mut stage_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(stage)
                .layout(Layout::top_down(Align::Min)),
        );
        stage_ui.set_clip_rect(stage);
        let stage_painter = stage_ui.painter().with_clip_rect(stage);

        // The poster is `contain`-fitted: a portrait clip leaves blurred wings
        // on both sides, a landscape clip fills the width.
        let contain = |width: u32, height: u32| {
            let (w, h) = (width.max(1) as f32, height.max(1) as f32);
            let scale = (stage.width() / w).min(stage.height() / h);
            Rect::from_center_size(stage.center(), Vec2::new(w, h) * scale)
        };
        let step = stage.height() + 16.0;
        for (item_index, item) in self.feed.iter().enumerate() {
            let delta = item_index as f32 - self.pager.position();
            let video = self.video_frames.get(&item.id);
            let (plate_width, plate_height) = match video {
                Some(frame) => (frame.width.max(1) as u32, frame.height.max(1) as u32),
                None => (item.width, item.height),
            };
            let target = contain(plate_width, plate_height).translate(Vec2::new(0.0, delta * step));
            if !target.intersects(stage) {
                continue;
            }
            let texture = video
                .map(|frame| frame.texture.clone())
                .or_else(|| self.art.get(&item.id).map(|art| art.poster.clone()));
            let waiting_on_active = waiting_for_frame && item.id == card.id && video.is_none();
            if let Some(texture) = texture {
                // The plate is square-cornered: it is the frame itself, and a
                // 12 px rounding here would notch the top edge wherever the
                // video meets the stage's edge. The stage does the rounding and
                // clips the plate with `mask_stage_corners` below.
                egui::Image::new(egui::load::SizedTexture::new(
                    texture.id(),
                    texture.resolution_vec2(),
                ))
                .fit_to_exact_size(target.size())
                .paint_at(&stage_ui, target);
                if waiting_on_active {
                    // The poster stands in until the first decoded frame lands;
                    // paint the spinner over it so buffering stays legible.
                    stage_painter.circle_filled(
                        target.center(),
                        20.0,
                        Color32::from_black_alpha(128),
                    );
                    stage_ui.put(
                        Rect::from_center_size(target.center(), Vec2::splat(28.0)),
                        egui::Spinner::new().size(20.0),
                    );
                }
            } else {
                stage_painter.rect_filled(target, egui::CornerRadius::ZERO, Color32::from_gray(20));
                stage_ui.put(
                    Rect::from_center_size(target.center(), Vec2::splat(28.0)),
                    egui::Spinner::new().size(20.0),
                );
            }
        }

        let bar_height = 44.0;
        let bar_top = stage.bottom() - bar_height;
        let bar = Rect::from_min_max(egui::pos2(stage.left(), bar_top), stage.max);

        // No bottom scrim: the caption sits directly over the video/poster.
        // A small top scrim keeps the item counter legible.

        // Top scrim: the same fade, but tessellated along the stage's rounded
        // top corners. A plain quad would paint black into the corner notches,
        // outside the rounding, which reads as a square smudge on the page.
        let radius = f32::from(stage_radius);
        let scrim_height = 72.0_f32.min(stage.height());
        let slices = 36;
        let mut top_mesh = egui::Mesh::default();
        for slice in 0..=slices {
            let t = slice as f32 / slices as f32;
            let down = scrim_height * t;
            let inset = if down < radius {
                let dy = radius - down;
                radius - (radius * radius - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            };
            let color = Color32::from_black_alpha((90.0 * (1.0 - t)) as u8);
            top_mesh.vertices.push(egui::epaint::Vertex {
                pos: egui::pos2(stage.left() + inset, stage.top() + down),
                uv: egui::Pos2::ZERO,
                color,
            });
            top_mesh.vertices.push(egui::epaint::Vertex {
                pos: egui::pos2(stage.right() - inset, stage.top() + down),
                uv: egui::Pos2::ZERO,
                color,
            });
        }
        for slice in 0..slices {
            let base = slice as u32 * 2;
            top_mesh.add_triangle(base, base + 1, base + 2);
            top_mesh.add_triangle(base + 2, base + 1, base + 3);
        }
        stage_painter.add(egui::Shape::mesh(top_mesh));

        // Item counter, top right.
        stage_painter.text(
            egui::pos2(stage.right() - 18.0, stage.top() + 18.0),
            Align2::RIGHT_CENTER,
            format!("{} / {}", index + 1, self.feed.len()),
            crate::theme::semibold(12.0),
            Color32::from_white_alpha(230),
        );

        // Honest media status, top left: a redacted engine error or a buffering
        // hint while the poster stands in for the first decoded frame.
        if let Some(snapshot) = &external {
            let badge = if let Some(error) = &snapshot.error {
                let mut message = error.clone();
                if message.chars().count() > 64 {
                    message = message.chars().take(63).collect::<String>() + "…";
                }
                Some(format!("{}: {message}", l.pick("Lỗi media", "Media error")))
            } else if waiting_for_frame {
                let loading = l.pick("Đang tải video", "Loading video");
                Some(match snapshot.source {
                    Some(source) => format!("{loading} · {}", source_label(l, source)),
                    None => loading.to_owned(),
                })
            } else {
                snapshot
                    .source
                    .map(|source| source_label(l, source).to_owned())
            };
            if let Some(label) = badge {
                let galley =
                    stage_painter.layout_no_wrap(label, crate::theme::medium(11.0), Color32::WHITE);
                let chip = Rect::from_min_size(
                    egui::pos2(stage.left() + 18.0, stage.top() + 10.0),
                    galley.size() + Vec2::new(18.0, 10.0),
                );
                stage_painter.rect_filled(chip, theme.radii.full, Color32::from_black_alpha(160));
                let text_pos = chip.min + Vec2::new(9.0, 5.0);
                stage_painter.galley(text_pos, galley, Color32::WHITE);
            }
        }

        // Feed load-more status, below the media badge: a pending hint, the
        // last outcome, or an honest error (for example a WAF challenge).
        let feed_more_note: Option<(String, Color32)> = if self.feed_loading_more {
            Some((
                l.pick("Đang tải thêm video…", "Loading more videos…")
                    .to_owned(),
                Color32::from_white_alpha(230),
            ))
        } else if let Some(error) = &self.feed_more_error {
            let mut message = error.clone();
            if message.chars().count() > 96 {
                message = message.chars().take(95).collect::<String>() + "…";
            }
            Some((
                format!(
                    "{}: {message}",
                    l.pick("Không tải thêm được", "Could not load more")
                ),
                theme.colours.warn,
            ))
        } else {
            self.feed_more_status
                .as_ref()
                .map(|status| (status.clone(), Color32::from_white_alpha(220)))
        };
        if let Some((label, color)) = feed_more_note {
            let galley = stage_painter.layout_no_wrap(label, crate::theme::medium(11.0), color);
            let chip = Rect::from_min_size(
                egui::pos2(stage.left() + 18.0, stage.top() + 44.0),
                galley.size() + Vec2::new(18.0, 10.0),
            );
            stage_painter.rect_filled(chip, theme.radii.full, Color32::from_black_alpha(160));
            let text_pos = chip.min + Vec2::new(9.0, 5.0);
            stage_painter.galley(text_pos, galley, color);
        }

        // Caption block, bottom-left, 56 px above the stage bottom (12 px above
        // the control bar). Bottom-up: search pill, "xem thêm", caption, author.
        let caption_left = stage.left() + 24.0;
        let caption_bottom = stage.bottom() - 56.0;
        let caption_width = (stage.width() * 0.52)
            .clamp(280.0, 620.0)
            .min((stage.right() - 96.0 - caption_left).max(200.0));
        let caption_rect = Rect::from_min_max(
            egui::pos2(
                caption_left,
                (caption_bottom - 190.0).max(stage.top() + 80.0),
            ),
            egui::pos2(caption_left + caption_width, caption_bottom),
        );

        let tag = card
            .hashtags
            .first()
            .map(|tag| tag.trim_start_matches('#').to_owned())
            .filter(|tag| !tag.is_empty());
        if !self.hide_captions {
            let expanded = self.expanded_captions.contains(&card.id);
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(caption_rect)
                    .layout(Layout::bottom_up(Align::Min)),
                |ui| {
                    ui.set_clip_rect(caption_rect);
                    ui.spacing_mut().item_spacing.y = 8.0;

                    // Search suggestion pill.
                    let pill_text = match &tag {
                        Some(tag) => {
                            format!("{} #{tag}", l.pick("Tìm kiếm", "Search"))
                        }
                        None => l.pick("Khám phá thêm", "Discover more").to_owned(),
                    };
                    let pill_font = crate::theme::medium(12.0);
                    let pill_text_width = ui.ctx().fonts_mut(|fonts| {
                        fonts
                            .layout_no_wrap(pill_text.clone(), pill_font.clone(), Color32::WHITE)
                            .size()
                            .x
                    });
                    let (pill_rect, pill) = ui.allocate_exact_size(
                        Vec2::new(pill_text_width + 38.0, 28.0),
                        Sense::click(),
                    );
                    ui.painter().rect_filled(
                        pill_rect,
                        egui::CornerRadius::same(theme.radii.full),
                        Color32::from_black_alpha(if pill.hovered() { 190 } else { 130 }),
                    );
                    widgets::paint_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            egui::pos2(pill_rect.left() + 17.0, pill_rect.center().y),
                            Vec2::splat(13.0),
                        ),
                        widgets::Icon::Search,
                        Color32::WHITE,
                    );
                    ui.painter().text(
                        egui::pos2(pill_rect.left() + 28.0, pill_rect.center().y),
                        Align2::LEFT_CENTER,
                        pill_text,
                        pill_font,
                        Color32::WHITE,
                    );
                    if pill.clicked()
                        && let Some(tag) = &tag
                    {
                        self.navigate(Route::Search(tag.clone()));
                    }

                    let base_format = egui::TextFormat {
                        font_id: crate::theme::font(theme.type_.caption),
                        color: Color32::WHITE,
                        ..Default::default()
                    };
                    let tag_format = egui::TextFormat {
                        font_id: crate::theme::semibold(theme.type_.caption),
                        color: theme.player.hashtag,
                        ..Default::default()
                    };
                    let mut job = egui::text::LayoutJob::default();
                    for (position, word) in card.caption.split(' ').enumerate() {
                        if position > 0 {
                            job.append(" ", 0.0, base_format.clone());
                        }
                        let format = if word.starts_with('#') && word.chars().count() > 1 {
                            tag_format.clone()
                        } else {
                            base_format.clone()
                        };
                        job.append(word, 0.0, format);
                    }
                    job.wrap.max_width = (caption_width - 2.0).max(80.0);
                    job.wrap.max_rows = if expanded { usize::MAX } else { 2 };
                    job.wrap.overflow_character = Some('…');
                    let clipped = !expanded
                        && ui
                            .ctx()
                            .fonts_mut(|fonts| fonts.layout_job(job.clone()).elided);
                    if clipped {
                        let more = ui.add(
                            egui::Label::new(
                                RichText::new(l.pick("xem thêm", "see more"))
                                    .font(crate::theme::semibold(12.0))
                                    .color(Color32::from_white_alpha(235)),
                            )
                            .sense(Sense::click()),
                        );
                        if more.clicked() {
                            self.expanded_captions.insert(card.id.clone());
                        }
                    }
                    ui.add(egui::Label::new(job));
                    let author_line = match &card.published {
                        Some(date) => format!("@{} · {date}", card.author_handle),
                        None => format!("@{}", card.author_handle),
                    };
                    let author = ui.add(
                        egui::Label::new(
                            RichText::new(author_line)
                                .font(crate::theme::semibold(15.0))
                                .color(Color32::WHITE),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    );
                    if author.clicked() {
                        self.navigate(Route::Profile(card.author_handle.clone()));
                    }
                },
            );
        }

        // Action rail: one column, 16 px from the stage's right edge and at
        // least 24 px above the control bar. Bottom-up: more, music, share,
        // save, comments, like, avatar.
        //
        // Every cluster is `widgets::ACTION_HEIGHT` tall (40 px chip, 4 px gap,
        // 14 px label) with `RAIL_GAP` between clusters, and the avatar is one
        // 48 px cell on the same axis. The rail's rect is derived from that
        // total, so the column is always exactly as tall as its content: the
        // labels can never reach the chip below and the avatar can never be
        // pushed off the top by an overflowing layout.
        const RAIL_GAP: f32 = 10.0;
        const RAIL_BUTTONS: f32 = 6.0; // more, music, share, save, comments, like
        let rail_width = theme.stage.action_rail;
        let rail_bottom = bar_top - 24.0;
        let rail_height =
            RAIL_BUTTONS * widgets::ACTION_HEIGHT + widgets::ACTION_WIDTH + RAIL_BUTTONS * RAIL_GAP;
        let rail = Rect::from_min_max(
            egui::pos2(
                stage.right() - 16.0 - rail_width,
                (rail_bottom - rail_height).max(stage.top() + 24.0),
            ),
            egui::pos2(stage.right() - 16.0, rail_bottom),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(rail)
                .layout(Layout::bottom_up(Align::Center)),
            |ui| {
                ui.set_clip_rect(stage);
                ui.spacing_mut().item_spacing.y = RAIL_GAP;
                if widgets::action_button(
                    ui,
                    &theme,
                    widgets::Icon::More,
                    l.pick("Thêm", "More"),
                    true,
                    false,
                    "",
                )
                .clicked()
                {
                    self.status_message = Some(
                        l.pick(
                            "Menu hành động khác chưa khả dụng",
                            "More actions are not available",
                        )
                        .to_owned(),
                    );
                }
                widgets::action_button(
                    ui,
                    &theme,
                    widgets::Icon::Music,
                    l.pick("Nhạc", "Sound"),
                    true,
                    false,
                    l.pick("Âm thanh gốc", "Original sound"),
                );
                let share = self.state(Capability::ShareLink);
                if widgets::action_button(
                    ui,
                    &theme,
                    widgets::Icon::Share,
                    &widgets::format_count(card.shares),
                    share.is_enabled(),
                    false,
                    l.state_reason(share),
                )
                .clicked()
                {
                    self.status_message = Some(
                        l.pick(
                            "Capability chia sẻ liên kết khả dụng (sao chép ở giai đoạn 2)",
                            "Share link capability is available (copy is Phase 2)",
                        )
                        .to_owned(),
                    );
                }
                let bookmarked = self.bookmarked.contains(&card.id);
                let bookmark = widgets::action_button(
                    ui,
                    &theme,
                    widgets::Icon::Bookmark,
                    l.pick("Lưu", "Save"),
                    true,
                    bookmarked,
                    "",
                );
                let bookmark = bookmark.on_hover_text(if self.signed_in {
                    l.pick(
                        "Lưu lên máy chủ và thiết bị",
                        "Save to the server and this device",
                    )
                } else {
                    l.pick(
                        "Lưu cục bộ trên thiết bị (đăng nhập để đồng bộ máy chủ)",
                        "Save locally on this device (sign in to sync with the server)",
                    )
                });
                if bookmark.clicked() {
                    self.toggle_bookmark();
                }
                let comments = self.state(Capability::Comments);
                if widgets::action_button(
                    ui,
                    &theme,
                    widgets::Icon::Comment,
                    &widgets::format_count(card.comments),
                    comments.is_enabled(),
                    false,
                    l.state_reason(comments),
                )
                .clicked()
                {
                    self.comments_open = !self.comments_open;
                }
                let liked = self.liked.contains(&card.id);
                let like_count = widgets::format_count(card.likes.saturating_add(u64::from(liked)));
                let like = widgets::action_button(
                    ui,
                    &theme,
                    widgets::Icon::Heart,
                    &like_count,
                    true,
                    liked,
                    "",
                );
                let like = like.on_hover_text(if self.signed_in {
                    l.pick(
                        "Thích trên máy chủ và thiết bị",
                        "Like on the server and this device",
                    )
                } else {
                    l.pick(
                        "Thích cục bộ trên thiết bị (đăng nhập để đồng bộ máy chủ)",
                        "Like locally on this device (sign in to sync with the server)",
                    )
                });
                if like.clicked() {
                    self.toggle_like();
                }
                // The avatar is one 48 px cell on the rail's axis, so its
                // centre is the same x as every chip below it. The follow
                // badge hangs off the bottom edge, inside the 10 px gap.
                let avatar = widgets::avatar(
                    ui,
                    &theme,
                    &card.id,
                    &card.author_handle,
                    widgets::ACTION_WIDTH,
                );
                if avatar.clicked() {
                    self.navigate(Route::Profile(card.author_handle.clone()));
                }
                let badge_centre = egui::pos2(avatar.rect.center().x, avatar.rect.bottom() - 6.0);
                let badge = Rect::from_center_size(badge_centre, Vec2::splat(20.0));
                ui.painter()
                    .circle_filled(badge_centre, 10.0, theme.player.accent);
                let plus = Stroke::new(1.8, Color32::WHITE);
                ui.painter().line_segment(
                    [
                        badge_centre - Vec2::new(4.0, 0.0),
                        badge_centre + Vec2::new(4.0, 0.0),
                    ],
                    plus,
                );
                ui.painter().line_segment(
                    [
                        badge_centre - Vec2::new(0.0, 4.0),
                        badge_centre + Vec2::new(0.0, 4.0),
                    ],
                    plus,
                );
                let badge_response =
                    ui.interact(badge, ui.scope_id().with("follow-badge"), Sense::click());
                if badge_response.clicked() {
                    self.navigate(Route::Profile(card.author_handle.clone()));
                }
                badge_response.on_hover_text(if self.signed_in {
                    l.pick("Mở hồ sơ để theo dõi", "Open the profile to follow")
                } else {
                    l.pick("Đăng nhập để theo dõi", "Sign in to follow")
                });
            },
        );

        // Progress scrub interaction: a 15 px hit strip above the control bar.
        let progress_bar = Rect::from_min_max(
            egui::pos2(stage.left(), bar_top - 3.0),
            egui::pos2(stage.right(), bar_top),
        );
        let progress_hit = Rect::from_min_max(
            egui::pos2(stage.left(), bar_top - 12.0),
            egui::pos2(stage.right(), bar_top + 3.0),
        );
        let scrub_response = ui.interact(
            progress_hit,
            ui.scope_id().with("player-progress-scrub"),
            Sense::click_and_drag(),
        );
        let pointer_fraction = scrub_response.interact_pointer_pos().map(|point| {
            ((point.x - progress_bar.left()) / progress_bar.width().max(1.0)).clamp(0.0, 1.0)
        });
        let mut display_scrub = self.scrub;
        if (scrub_response.is_pointer_button_down_on() || scrub_response.dragged())
            && let Some(fraction) = pointer_fraction
        {
            display_scrub = Some(fraction);
            self.scrub = Some(fraction);
        }
        if scrub_response.clicked()
            && let Some(fraction) = pointer_fraction
        {
            display_scrub = Some(fraction);
        }
        let mut committed_target = None;
        if scrub_response.drag_stopped() || scrub_response.clicked() {
            if let Some(fraction) = display_scrub {
                let target = f64::from(fraction) * duration;
                self.pending_seek_s = Some(target);
                if external.is_none() {
                    self.play_position_s = target;
                }
                committed_target = Some(target);
            }
            self.scrub = None;
        }
        let shown_fraction = display_scrub
            .map(|fraction| fraction.clamp(0.0, 1.0))
            .unwrap_or_else(|| (position / duration.max(0.001)).clamp(0.0, 1.0) as f32);
        let shown_position = if let Some(fraction) = display_scrub {
            f64::from(fraction) * duration
        } else if let Some(target) = committed_target {
            target
        } else {
            position
        };
        if scrub_response.hovered() || scrub_response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Bottom control bar: a 44 px strip with the progress bar across the
        // full width just above it.
        stage_painter.rect_filled(
            bar,
            egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: stage_radius,
                se: stage_radius,
            },
            Color32::from_black_alpha(150),
        );
        let bar_inner = bar.shrink2(Vec2::new(10.0, 5.0));
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(bar_inner)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_clip_rect(stage);
                ui.spacing_mut().item_spacing.x = 8.0;
                let (play_rect, play) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                if play.hovered() {
                    ui.painter().circle_filled(
                        play_rect.center(),
                        14.0,
                        Color32::from_white_alpha(28),
                    );
                }
                widgets::paint_icon(
                    ui.painter(),
                    play_rect.shrink(7.0),
                    if playing {
                        widgets::Icon::Pause
                    } else {
                        widgets::Icon::Play
                    },
                    Color32::WHITE,
                );
                widgets::focus_ring(ui, &theme, &play);
                if play.clicked() {
                    self.toggle_playing();
                }
                play.on_hover_text(if playing {
                    l.pick("Tạm dừng", "Pause")
                } else {
                    l.pick("Phát", "Play")
                });
                ui.label(
                    RichText::new(format!(
                        "{} / {}",
                        clock(shown_position.floor().max(0.0) as u32),
                        clock(duration.round().max(1.0) as u32)
                    ))
                    .font(crate::theme::medium(12.0))
                    .color(theme.player.text_secondary),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.spacing_mut().button_padding = Vec2::new(10.0, 3.0);
                    let chip = |ui: &mut Ui, label: String, active: bool| {
                        let fill = if active {
                            color::mix(theme.player.accent, Color32::BLACK, 0.10)
                        } else {
                            Color32::from_black_alpha(90)
                        };
                        ui.add(
                            egui::Button::new(
                                RichText::new(label)
                                    .font(crate::theme::medium(12.0))
                                    .color(Color32::WHITE),
                            )
                            .fill(fill)
                            .corner_radius(theme.radii.full)
                            .min_size(Vec2::new(0.0, 26.0)),
                        )
                    };
                    if chip(
                        ui,
                        l.pick("Toàn màn hình", "Fullscreen").to_owned(),
                        self.fullscreen,
                    )
                    .clicked()
                    {
                        self.toggle_fullscreen(ui.ctx());
                    }
                    let mute_label = if self.muted {
                        l.pick("Tắt tiếng", "Muted").to_owned()
                    } else {
                        l.pick("Tiếng", "Sound").to_owned()
                    };
                    let mute_response = chip(ui, mute_label, self.muted);
                    if mute_response.clicked() {
                        self.muted = !self.muted;
                    }
                    let audio_note = match &external {
                        Some(snapshot) => audio_tooltip(l, snapshot),
                        None => l
                            .pick("Chưa nối engine media", "No media engine attached")
                            .to_owned(),
                    };
                    mute_response.on_hover_text(audio_note.clone());
                    ui.spacing_mut().slider_width = 72.0;
                    let volume_response = ui.add(
                        egui::Slider::new(&mut self.volume, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    );
                    volume_response.on_hover_text(audio_note);
                    let speed = match self.speed {
                        value if (value - 1.25).abs() < f32::EPSILON => "1.25×",
                        value if (value - 1.5).abs() < f32::EPSILON => "1.5×",
                        value if (value - 2.0).abs() < f32::EPSILON => "2×",
                        _ => "1×",
                    };
                    if chip(
                        ui,
                        format!("{} {speed}", l.pick("Tốc độ", "Speed")),
                        self.speed > 1.0,
                    )
                    .clicked()
                    {
                        self.speed = if self.speed < 1.25 {
                            1.25
                        } else if self.speed < 1.5 {
                            1.5
                        } else if self.speed < 2.0 {
                            2.0
                        } else {
                            1.0
                        };
                    }
                    if chip(
                        ui,
                        l.pick("Xóa chữ", "Hide text").to_owned(),
                        self.hide_captions,
                    )
                    .clicked()
                    {
                        self.hide_captions = !self.hide_captions;
                    }
                    let auto_response = chip(
                        ui,
                        l.pick("Tự động chuyển", "Auto-play").to_owned(),
                        self.auto_advance,
                    );
                    if auto_response.clicked() {
                        self.auto_advance = !self.auto_advance;
                    }
                    auto_response.on_hover_text(l.pick(
                        "Tự động chuyển mục khi hết video; tắt để lặp lại video hiện tại",
                        "Advance to the next item when the clip ends; off loops the current clip",
                    ));
                });
            },
        );

        // Progress: 3 px (5 px while active) across the full stage width, with
        // a draggable knob and a time preview while scrubbing.
        let active_progress = display_scrub.is_some() || scrub_response.hovered();
        let progress_height = if active_progress { 5.0 } else { 3.0 };
        let progress_bar = Rect::from_min_max(
            egui::pos2(stage.left(), bar_top - progress_height),
            egui::pos2(stage.right(), bar_top),
        );
        stage_painter.rect_filled(progress_bar, 0, Color32::from_black_alpha(110));
        stage_painter.rect_filled(
            Rect::from_min_size(
                progress_bar.min,
                Vec2::new(progress_bar.width() * shown_fraction, progress_bar.height()),
            ),
            0,
            theme.player.accent,
        );
        if active_progress {
            let knob = egui::pos2(
                progress_bar.left() + progress_bar.width() * shown_fraction,
                progress_bar.center().y,
            );
            stage_painter.circle_filled(knob, 5.0, Color32::WHITE);
            stage_painter.circle_filled(knob, 3.0, theme.player.accent);
            if let Some(fraction) = display_scrub {
                let label = clock((f64::from(fraction) * duration).floor().max(0.0) as u32);
                let galley = stage_painter.layout_no_wrap(
                    label,
                    crate::theme::semibold(11.0),
                    Color32::WHITE,
                );
                let label_center = egui::pos2(
                    knob.x.clamp(stage.left() + 40.0, stage.right() - 40.0),
                    bar_top - 22.0,
                );
                let chip =
                    Rect::from_center_size(label_center, galley.size() + Vec2::new(12.0, 6.0));
                stage_painter.rect_filled(chip, theme.radii.full, Color32::from_black_alpha(190));
                let text_pos = chip.center() - galley.size() * 0.5;
                stage_painter.galley(text_pos, galley, Color32::WHITE);
            }
        }

        // egui clips to rectangles, not to rounded rects, so the square-cornered
        // video plate would paint into the stage's corner notches wherever it
        // reaches an edge. Repaint the four notches with the page colour so the
        // 12 px rounding stays crisp; this runs before the comment drawer, which
        // is separate chrome and is never clipped by the stage.
        mask_stage_corners(ui.painter(), stage, radius, theme.colours.bg_base);

        if self.comments_open {
            self.comments_drawer(ui, &theme, &card);
        }
    }
    fn comments_drawer(&mut self, ui: &mut Ui, theme: &Theme, card: &FeedCard) {
        let l = self.language;
        let screen = ui.max_rect();
        let width = 360.0_f32.min(screen.width() * 0.38);
        let rect = Rect::from_min_max(
            egui::pos2(screen.right() - width - 12.0, screen.top() + 12.0),
            egui::pos2(screen.right() - 12.0, screen.bottom() - 12.0),
        );
        // The drawer is a deliberate solid surface: long-form text stays crisp
        // and it keeps the blurred-panel budget for the video chrome.
        self.budget.decline();
        widgets::soft_shadow(ui.painter(), rect, theme.radii.lg);
        glass::paint_solid(
            ui.painter(),
            rect,
            theme.radii.lg,
            color::mix(theme.colours.bg_elevated, theme.colours.bg_base, 0.12),
        );
        let inner = rect.shrink(14.0);
        let signed_in = self.signed_in;
        let mut submit_comment = false;
        let mut login_requested = false;
        let mut retry_requested = false;
        let item_id = card.id.trim().to_owned();
        if self.comments_item.as_deref() != Some(item_id.as_str()) {
            let legacy_loaded = self.comments_item.is_none()
                && (self
                    .comment_thread
                    .as_ref()
                    .is_some_and(|thread| thread.item_id == item_id)
                    || (self.comment_thread.is_none() && self.comments_error.is_some()));
            self.comments_item = Some(item_id.clone());
            if !legacy_loaded {
                self.comment_thread = None;
                self.comments_error = None;
            }
            self.comments_loading = false;
            self.comment_request = None;
        }
        if !item_id.is_empty()
            && self
                .comment_thread
                .as_ref()
                .is_none_or(|thread| thread.item_id != item_id)
            && self.comments_error.is_none()
            && !self.comments_loading
            && self.comment_request.is_none()
        {
            self.comments_loading = true;
            self.comment_request = Some(item_id.clone());
        }
        let loading = self.comments_loading;
        let thread = self
            .comment_thread
            .clone()
            .filter(|thread| thread.item_id == card.id);
        let total = thread
            .as_ref()
            .map(|thread| thread.total)
            .unwrap_or(card.comments);
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_clip_rect(inner);
                ui.horizontal(|ui| {
                    widgets::section_title(
                        ui,
                        theme,
                        &match l {
                            Language::Vi => format!(
                                "Bình luận ({})",
                                widgets::format_count(total)
                            ),
                            Language::En => format!(
                                "Comments ({})",
                                widgets::format_count(total)
                            ),
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_button(
                            ui,
                            theme,
                            widgets::Icon::Close,
                            l.pick("Đóng bình luận", "Close comments"),
                        )
                        .clicked()
                        {
                            self.comments_open = false;
                        }
                    });
                });
                ui.add_space(10.0);
                if let Some(thread) = thread {
                    if thread.comments.is_empty() {
                        widgets::empty_state(
                            ui,
                            theme,
                            l.pick("Chưa có bình luận", "No comments yet"),
                            l.pick(
                                "API công khai trả về danh sách rỗng cho mục này.",
                                "The public API returned an empty list for this item.",
                            ),
                        );
                    } else {
                        let max_height = (inner.height() * 0.62).max(80.0);
                        egui::ScrollArea::vertical()
                            .id_salt("comments-scroll")
                            .auto_shrink([false, true])
                            .max_height(max_height)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 10.0;
                                for comment in &thread.comments {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("@{}", comment.author))
                                                    .font(crate::theme::semibold(12.0))
                                                    .color(theme.colours.text_primary),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if comment.replies > 0 {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "{} {}",
                                                                l.pick("Trả lời", "Replies"),
                                                                widgets::format_count(
                                                                    comment.replies
                                                                )
                                                            ))
                                                            .size(11.0)
                                                            .color(theme.colours.text_tertiary),
                                                        );
                                                    }
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} {}",
                                                            l.pick("Thích", "Likes"),
                                                            widgets::format_count(comment.likes)
                                                        ))
                                                        .size(11.0)
                                                        .color(theme.colours.text_tertiary),
                                                    );
                                                },
                                            );
                                        });
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&comment.text)
                                                    .size(theme.type_.caption)
                                                    .color(theme.colours.text_primary),
                                            )
                                            .wrap(),
                                        );
                                    });
                                    ui.separator();
                                }
                            });
                        if thread.comments.len() as u64 >= 20 && thread.total > 20 {
                            widgets::hint(
                                ui,
                                theme,
                                &match l {
                                    Language::Vi => format!(
                                        "Đang hiển thị {} / {} bình luận công khai (một trang, chỉ đọc).",
                                        thread.comments.len(),
                                        widgets::format_count(thread.total)
                                    ),
                                    Language::En => format!(
                                        "Showing {} / {} public comments (one read-only page).",
                                        thread.comments.len(),
                                        widgets::format_count(thread.total)
                                    ),
                                },
                            );
                        }
                    }
                } else if item_id.is_empty() {
                    widgets::empty_state(
                        ui,
                        theme,
                        l.pick(
                            "Mục thiếu mã nhận dạng",
                            "Item id is missing",
                        ),
                        l.pick(
                            "Không thể tải bình luận khi mục không có mã nhận dạng.",
                            "Comments cannot be loaded when the item has no identifier.",
                        ),
                    );
                } else if loading {
                    widgets::empty_state(
                        ui,
                        theme,
                        l.pick("Đang tải bình luận...", "Loading comments..."),
                        l.pick(
                            "Đang yêu cầu API bình luận công khai cho mục này.",
                            "Loading the public comments API for this item.",
                        ),
                    );
                } else if let Some(error) = &self.comments_error {
                    widgets::empty_state(
                        ui,
                        theme,
                        l.pick(
                            "Không tải được bình luận",
                            "Comments could not be loaded",
                        ),
                        error,
                    );
                    ui.vertical_centered(|ui| {
                        if widgets::button(ui, theme, l.pick("Thử lại", "Retry")).clicked() {
                            retry_requested = true;
                        }
                    });
                } else {
                    widgets::empty_state(
                        ui,
                        theme,
                        l.pick("Chưa có bình luận", "No comments yet"),
                        l.pick(
                            "Endpoint bình luận công khai sẵn sàng; mở một mục để nạp luồng chỉ đọc.",
                            "The public comments endpoint is available; open an item to load its read-only thread.",
                        ),
                    );
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if signed_in {
                        let send_label = l.pick("Gửi", "Send");
                        ui.horizontal(|ui| {
                            let input = egui::TextEdit::singleline(&mut self.comment_draft)
                                .id(egui::Id::unique(("comment-draft", &card.id)))
                                .hint_text(l.pick("Thêm bình luận...", "Add a comment..."))
                                .desired_width((ui.available_width() - 96.0).max(100.0))
                                .margin(egui::Margin::symmetric(8, 4));
                            let response = ui.add(input);
                            widgets::focus_ring(ui, theme, &response);
                            let can_send = !self.comment_draft.trim().is_empty();
                            ui.add_enabled_ui(can_send, |ui| {
                                if widgets::button(ui, theme, send_label).clicked() {
                                    submit_comment = true;
                                }
                            });
                        });
                    } else {
                        if widgets::login_button(
                            ui,
                            theme,
                            l.pick("Đăng nhập để bình luận", "Sign in to comment"),
                            l.pick(
                                "Mở cửa sổ đăng nhập TikTok riêng tư",
                                "Open the isolated TikTok sign-in window",
                            ),
                        )
                        .clicked()
                        {
                            login_requested = true;
                        }
                        widgets::hint(
                            ui,
                            theme,
                            l.pick(
                                "Đăng nhập trên cửa sổ TikTok riêng tư để bình luận. Client không thu thập mật khẩu.",
                                "Sign in through the isolated TikTok window to comment. The client never collects passwords.",
                            ),
                        );
                    }
                });
            },
        );
        if submit_comment {
            self.submit_comment(&card.id);
        }
        if login_requested {
            self.request_login();
        }
        if retry_requested {
            self.retry_comments(&item_id);
        }
    }

    fn explore_view(&mut self, ui: &mut Ui) {
        let theme = self.theme.clone();
        let l = self.language;
        ui.add_space(theme.space.s4);
        widgets::section_title(ui, &theme, l.route_title(&Route::Explore));
        widgets::hint(
            ui,
            &theme,
            l.pick(
                "Chip danh mục đến từ trang server-rendered ở giai đoạn 2. Lưới bị chặn, nên đây là trạng thái được thiết kế, không phải spinner.",
                "Category chips come from the server-rendered page in Phase 2. \
                 The grid is gated, so it is a designed state, not a spinner.",
            ),
        );
        ui.add_space(theme.space.s3);
        ui.horizontal_wrapped(|ui| {
            for chip in [
                l.pick("Dành cho bạn", "For You"),
                l.pick("Âm nhạc", "Music"),
                "Live",
                l.pick("Game", "Gaming"),
                l.pick("Thể thao", "Sports"),
                l.pick("Ẩm thực", "Food"),
            ] {
                let state = self.state(Capability::ItemDetail);
                let response = widgets::button(ui, &theme, chip);
                if !state.is_enabled() {
                    response.on_hover_text(l.state_reason(state));
                }
            }
        });
        ui.add_space(theme.space.s4);
        widgets::capability_panel(
            ui,
            &theme,
            l,
            self.state(Capability::ItemDetail),
            l.pick("Lưới khám phá", "Explore grid"),
            l.pick(
                "Panel mục cần request có chứng thực mà client chưa tạo cho route này. Client không giải thử thách và không vượt giới hạn tần suất.",
                "Item panels need an attested request this client does not produce for this route. The client does not solve a challenge or bypass a rate limit.",
            ),
        );
        ui.add_space(theme.space.s3);
        widgets::capability_panel(
            ui,
            &theme,
            l,
            self.state(Capability::Live),
            "LIVE",
            l.pick(
                "Khám phá live cũng bị kiểm soát truy cập; mục này được liệt kê để sự vắng mặt là rõ ràng.",
                "Live discovery is access-controlled too; it is listed so the absence is explicit.",
            ),
        );
        ui.add_space(theme.space.s4);
        widgets::empty_state(
            ui,
            &theme,
            l.pick("Không có gì để duyệt ngoại tuyến", "Nothing to browse offline"),
            l.pick(
                "Giai đoạn 2 đọc các endpoint công khai ẩn danh. Khám phá vẫn chờ data plane được cấp phép.",
                "Phase 2 reads public anonymous endpoints. Explore still waits for the authorized data plane.",
            ),
        );
    }

    fn following_view(&mut self, ui: &mut Ui) {
        let theme = self.theme.clone();
        let l = self.language;
        let signed_in = self.signed_in;
        let mut request_login = false;
        let mut retry = false;
        let mut load_more = false;
        let mut open_item: Option<String> = None;

        if signed_in
            && !self.following_loaded
            && !self.following_loading
            && self.following_error.is_none()
        {
            self.following_requested = true;
            self.following_loading = true;
        }
        let loading = self.following_loading;
        let exhausted = self.following_more_exhausted;
        let loaded = self.following_loaded;
        let error = self.following_error.clone();
        let status = self.following_status.clone();
        let cards = self.following_feed.clone();

        egui::ScrollArea::vertical()
            .id_salt("following-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(theme.space.s6);
                widgets::section_title(ui, &theme, l.route_title(&Route::Following));
                if !signed_in {
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick(
                            "Feed theo dõi cần tài khoản TikTok. Đăng nhập bằng cửa sổ riêng tư để xem video từ những người bạn theo dõi.",
                            "The Following feed needs a TikTok account. Sign in through the isolated window to see videos from people you follow.",
                        ),
                    );
                    ui.add_space(theme.space.s4);
                    if widgets::login_button(
                        ui,
                        &theme,
                        l.pick("Đăng nhập để xem Following", "Sign in to view Following"),
                        l.pick(
                            "Mở cửa sổ đăng nhập TikTok riêng tư",
                            "Open the isolated TikTok sign-in window",
                        ),
                    )
                    .clicked()
                    {
                        request_login = true;
                    }
                    ui.add_space(theme.space.s4);
                    widgets::capability_panel(
                        ui,
                        &theme,
                        l,
                        self.state(Capability::AnonymousSession),
                        l.pick(
                            "Phiên ẩn danh đang hoạt động",
                            "Anonymous session is active",
                        ),
                        l.pick(
                            "Bạn có thể duyệt mẫu fixture công khai và điều hướng mà không cần tài khoản.",
                            "You can browse the public fixture sample and use navigation without an account.",
                        ),
                    );
                    return;
                }

                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Video từ những tài khoản bạn theo dõi, tải qua phiên đã lưu trên thiết bị.",
                        "Videos from accounts you follow, loaded through the session persisted on this device.",
                    ),
                );
                ui.add_space(theme.space.s4);

                if cards.is_empty() {
                    if loading {
                        widgets::empty_state(
                            ui,
                            &theme,
                            l.pick("Đang tải Following...", "Loading Following..."),
                            l.pick(
                                "Đang lấy trang đầu tiên từ TikTok.",
                                "Fetching the first page from TikTok.",
                            ),
                        );
                    } else if let Some(error) = &error {
                        widgets::empty_state(
                            ui,
                            &theme,
                            l.pick("Không tải được Following", "Could not load Following"),
                            error,
                        );
                        if widgets::button(ui, &theme, l.pick("Thử lại", "Retry")).clicked() {
                            retry = true;
                        }
                    } else if loaded {
                        widgets::empty_state(
                            ui,
                            &theme,
                            l.pick("Chưa có video nào để hiển thị", "No videos to show yet"),
                            l.pick(
                                "Tài khoản bạn theo dõi chưa có video mới trong lần tải này.",
                                "Accounts you follow have no new videos in this load.",
                            ),
                        );
                    }
                    return;
                }

                if let Some(status) = &status {
                    widgets::hint(ui, &theme, status);
                    ui.add_space(theme.space.s2);
                }
                ui.spacing_mut().item_spacing.y = 6.0;
                for card in &cards {
                    let stats = format!(
                        "@{} · {} {} · {} {}",
                        card.author_handle,
                        widgets::format_count(card.likes),
                        l.pick("thích", "likes"),
                        widgets::format_count(card.comments),
                        l.pick("bình luận", "comments")
                    );
                    let response =
                        widgets::list_row(ui, &theme, &card.caption, |ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&card.caption)
                                        .font(crate::theme::medium(theme.type_.body))
                                        .color(theme.colours.text_primary),
                                )
                                .truncate(),
                            );
                            ui.label(
                                RichText::new(&stats)
                                    .size(theme.type_.count)
                                    .color(theme.colours.text_secondary),
                            );
                        });
                    if response.clicked() {
                        open_item = Some(card.id.clone());
                    }
                }
                ui.add_space(theme.space.s4);
                if exhausted {
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick(
                            "Đã tải hết video Following.",
                            "All Following videos are loaded.",
                        ),
                    );
                } else {
                    ui.add_enabled_ui(!loading, |ui| {
                        let label = if loading {
                            l.pick("Đang tải thêm...", "Loading more...")
                        } else {
                            l.pick("Tải thêm", "Load more")
                        };
                        if widgets::button(ui, &theme, label).clicked() {
                            load_more = true;
                        }
                    });
                }
            });

        if request_login {
            self.request_login();
        }
        if retry {
            self.retry_following();
        }
        if load_more && !self.following_loading && !self.following_more_exhausted {
            self.following_more_requested = true;
            self.following_loading = true;
            self.following_error = None;
            self.following_status = None;
        }
        if let Some(id) = open_item {
            if self.feed.iter().any(|card| card.id == id) {
                self.navigate(Route::Item(id));
            } else {
                self.status_message = Some(match l {
                    Language::Vi => format!("Video {id} không có trong feed hiện tại"),
                    Language::En => format!("Video {id} is not in the current feed"),
                });
            }
        }
    }

    fn profile_view(&mut self, ui: &mut Ui, handle: &str) {
        let theme = self.theme.clone();
        let l = self.language;
        let signed_in = self.signed_in;
        let profile = self
            .profile
            .as_ref()
            .filter(|profile| profile.handle.eq_ignore_ascii_case(handle))
            .cloned();

        if signed_in
            && let Some(profile) = &profile
            && !profile.sec_uid.is_empty()
            && self.profile_videos_for.as_deref() != Some(handle)
        {
            self.profile_videos.clear();
            self.profile_videos_for = Some(handle.to_owned());
            self.profile_videos_loading = true;
            self.profile_videos_error = None;
            self.profile_videos_request = Some((handle.to_owned(), profile.sec_uid.clone()));
        }

        let videos_for_handle = self.profile_videos_for.as_deref() == Some(handle);
        let videos_loading = videos_for_handle && self.profile_videos_loading;
        let videos_error = if videos_for_handle {
            self.profile_videos_error.clone()
        } else {
            None
        };
        let videos = if videos_for_handle {
            self.profile_videos.clone()
        } else {
            Vec::new()
        };
        let follow_key = profile
            .as_ref()
            .map(|profile| {
                if profile.user_id.is_empty() {
                    profile.sec_uid.clone()
                } else {
                    profile.user_id.clone()
                }
            })
            .unwrap_or_default();
        let followed = !follow_key.is_empty() && self.followed_accounts.contains(&follow_key);

        let mut request_login = false;
        let mut toggle_follow = false;
        let mut retry_videos = false;
        let mut open_item: Option<String> = None;

        egui::ScrollArea::vertical()
            .id_salt("profile-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(theme.space.s6);
                ui.horizontal(|ui| {
                    widgets::avatar(ui, &theme, handle, handle, 96.0);
                    ui.add_space(theme.space.s4);
                    ui.vertical(|ui| {
                        let title = match &profile {
                            Some(profile) if !profile.nickname.trim().is_empty() => {
                                format!("{} (@{handle})", profile.nickname.trim())
                            }
                            _ => format!("@{handle}"),
                        };
                        ui.horizontal(|ui| {
                            widgets::section_title(ui, &theme, &title);
                            if let Some(profile) = &profile
                                && profile.verified
                            {
                                let verified_bg = color::mix(
                                    theme.colours.bg_elevated,
                                    theme.colours.success,
                                    0.25,
                                );
                                let _ = widgets::pill(
                                    ui,
                                    &theme,
                                    l.pick("Đã xác minh", "Verified"),
                                    color::readable_text(verified_bg),
                                    verified_bg,
                                );
                            }
                        });
                        if let Some(profile) = &profile {
                            if !profile.signature.trim().is_empty() {
                                ui.label(
                                    RichText::new(profile.signature.trim())
                                        .size(theme.type_.caption)
                                        .color(theme.colours.text_secondary),
                                );
                            }
                            widgets::hint(
                                ui,
                                &theme,
                                if signed_in {
                                    l.pick(
                                        "Tiêu đề hồ sơ từ phiên TikTok đã lưu · oEmbed đã phân tích",
                                        "Profile header from the persisted TikTok session · oEmbed parsed",
                                    )
                                } else {
                                    l.pick(
                                        "Tiêu đề công khai từ trang SSR ẩn danh · oEmbed đã phân tích",
                                        "Public header from the anonymous SSR page · oEmbed parsed",
                                    )
                                },
                            );
                            ui.horizontal(|ui| {
                                for (label, value) in [
                                    (
                                        l.pick("Đang theo dõi", "Following"),
                                        widgets::format_count(profile.following),
                                    ),
                                    (
                                        l.pick("Người theo dõi", "Followers"),
                                        widgets::format_count(profile.followers),
                                    ),
                                    (
                                        l.pick("Lượt thích", "Likes"),
                                        widgets::format_count(profile.likes),
                                    ),
                                    (
                                        l.pick("Video", "Videos"),
                                        widgets::format_count(profile.videos),
                                    ),
                                ] {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(value)
                                                .size(theme.type_.author)
                                                .strong()
                                                .color(theme.colours.text_primary),
                                        );
                                        ui.label(
                                            RichText::new(label)
                                                .size(theme.type_.count)
                                                .color(theme.colours.text_tertiary),
                                        );
                                    });
                                    ui.add_space(theme.space.s4);
                                }
                            });
                        } else {
                            widgets::hint(
                                ui,
                                &theme,
                                l.pick(
                                    "Chưa tải hồ sơ công khai cho tài khoản này · chỉ có handle từ mục",
                                    "Public profile not loaded for this account · only the handle from the item",
                                ),
                            );
                            ui.horizontal(|ui| {
                                for (label, value) in [
                                    (l.pick("Đang theo dõi", "Following"), "—"),
                                    (l.pick("Người theo dõi", "Followers"), "—"),
                                    (l.pick("Lượt thích", "Likes"), "—"),
                                ] {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(value)
                                                .size(theme.type_.author)
                                                .strong()
                                                .color(theme.colours.text_primary),
                                        );
                                        ui.label(
                                            RichText::new(label)
                                                .size(theme.type_.count)
                                                .color(theme.colours.text_tertiary),
                                        );
                                    });
                                    ui.add_space(theme.space.s4);
                                }
                            });
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if signed_in {
                            let can_follow = profile.as_ref().is_some_and(|profile| {
                                !profile.user_id.is_empty() || !profile.sec_uid.is_empty()
                            });
                            let response =
                                widgets::button(ui, &theme, l.follow(followed && can_follow));
                            if !can_follow {
                                response.on_hover_text(l.pick(
                                    "Chưa tải được hồ sơ để theo dõi",
                                    "The profile is not loaded yet",
                                ));
                            } else if response.clicked() {
                                toggle_follow = true;
                            }
                        } else if widgets::login_button(
                            ui,
                            &theme,
                            l.pick("Đăng nhập để theo dõi", "Sign in to follow"),
                            l.pick(
                                "Mở cửa sổ đăng nhập TikTok riêng tư",
                                "Open the isolated TikTok sign-in window",
                            ),
                        )
                        .clicked()
                        {
                            request_login = true;
                        }
                    });
                });
                ui.add_space(theme.space.s6);
                ui.horizontal(|ui| {
                    for (icon, label, route) in [
                        (
                            widgets::Icon::Play,
                            l.pick("Video", "Videos"),
                            Route::Profile(handle.to_owned()),
                        ),
                        (
                            widgets::Icon::Heart,
                            l.pick("Đã thích", "Liked"),
                            Route::Profile(handle.to_owned()),
                        ),
                        (
                            widgets::Icon::Repeat,
                            l.pick("Đăng lại", "Reposts"),
                            Route::Profile(handle.to_owned()),
                        ),
                    ] {
                        let active =
                            std::mem::discriminant(&self.route) == std::mem::discriminant(&route);
                        let response =
                            widgets::nav_button(ui, &theme, Some(icon), label, active, true);
                        if response.clicked() {
                            self.navigate(route);
                        }
                    }
                });
                ui.add_space(theme.space.s3);

                if !signed_in {
                    widgets::empty_state(
                        ui,
                        &theme,
                        l.pick(
                            "Đăng nhập để xem video của hồ sơ",
                            "Sign in to see this profile's videos",
                        ),
                        l.pick(
                            "Lưới video hồ sơ được tải qua endpoint có phiên. Đăng nhập bằng cửa sổ TikTok riêng tư để xem danh sách.",
                            "The profile video grid loads through the authenticated endpoint. Sign in through the isolated TikTok window to see the list.",
                        ),
                    );
                } else if profile
                    .as_ref()
                    .is_some_and(|profile| profile.sec_uid.is_empty())
                {
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick(
                            "Hồ sơ này chưa có sec_uid; không thể tải lưới video.",
                            "This profile has no sec_uid; the video grid cannot load.",
                        ),
                    );
                } else if profile.is_none() {
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick(
                            "Chưa tải được hồ sơ cho tài khoản này.",
                            "The profile has not loaded for this account yet.",
                        ),
                    );
                } else if videos_loading {
                    widgets::empty_state(
                        ui,
                        &theme,
                        l.pick(
                            "Đang tải video của hồ sơ...",
                            "Loading profile videos...",
                        ),
                        l.pick(
                            "Đang lấy danh sách bài đăng từ TikTok.",
                            "Fetching the post list from TikTok.",
                        ),
                    );
                } else if let Some(error) = &videos_error {
                    widgets::empty_state(
                        ui,
                        &theme,
                        l.pick(
                            "Không tải được video hồ sơ",
                            "Could not load profile videos",
                        ),
                        error,
                    );
                    if widgets::button(ui, &theme, l.pick("Thử lại", "Retry")).clicked() {
                        retry_videos = true;
                    }
                } else if videos.is_empty() {
                    widgets::empty_state(
                        ui,
                        &theme,
                        l.pick("Chưa có video", "No videos yet"),
                        l.pick(
                            "Hồ sơ này chưa có video công khai trong lần tải này.",
                            "This profile has no public videos in this load.",
                        ),
                    );
                } else {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for card in &videos {
                        let stats = format!(
                            "@{} · {} {}",
                            card.author_handle,
                            widgets::format_count(card.likes),
                            l.pick("thích", "likes")
                        );
                        let response =
                            widgets::list_row(ui, &theme, &card.caption, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&card.caption)
                                            .font(crate::theme::medium(theme.type_.body))
                                            .color(theme.colours.text_primary),
                                    )
                                    .truncate(),
                                );
                                ui.label(
                                    RichText::new(&stats)
                                        .size(theme.type_.count)
                                        .color(theme.colours.text_secondary),
                                );
                            });
                        if response.clicked() {
                            open_item = Some(card.id.clone());
                        }
                    }
                }
                ui.add_space(theme.space.s4);
            });

        if request_login {
            self.request_login();
        }
        if toggle_follow {
            self.toggle_follow_profile(handle);
        }
        if retry_videos {
            self.retry_profile_videos(handle);
        }
        if let Some(id) = open_item {
            if self.feed.iter().any(|card| card.id == id) {
                self.navigate(Route::Item(id));
            } else {
                self.status_message = Some(match l {
                    Language::Vi => format!("Video {id} không có trong feed hiện tại"),
                    Language::En => format!("Video {id} is not in the current feed"),
                });
            }
        }
    }

    fn upload_view(&mut self, ui: &mut Ui) {
        let theme = self.theme.clone();
        let l = self.language;
        let mut request_login = false;
        let mut pick_file = false;
        let mut start_upload = false;
        let path = self.upload_path.clone();
        let busy = self.upload_busy;
        let status = self.upload_status.clone();
        let error = self.upload_error.clone();

        egui::ScrollArea::vertical()
            .id_salt("upload-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(theme.space.s4);
                widgets::section_title(ui, &theme, l.route_title(&Route::Upload));
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Chọn một tệp MP4 rồi đăng lên TikTok bằng phiên đã lưu trên thiết bị.",
                        "Pick an MP4 file and publish it to TikTok through the session persisted on this device.",
                    ),
                );
                ui.add_space(theme.space.s4);
                if !self.signed_in {
                    if widgets::login_button(
                        ui,
                        &theme,
                        l.pick("Đăng nhập để đăng video", "Sign in to upload"),
                        l.pick(
                            "Mở cửa sổ đăng nhập TikTok riêng tư",
                            "Open the isolated TikTok sign-in window",
                        ),
                    )
                    .clicked()
                    {
                        request_login = true;
                    }
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick(
                            "Đăng nhập bằng cửa sổ riêng tư để mở trình chọn tệp MP4 và đăng video.",
                            "Sign in through the isolated window to open the MP4 picker and upload.",
                        ),
                    );
                    return;
                }

                if widgets::button(ui, &theme, l.pick("Chọn tệp MP4", "Choose MP4 file")).clicked()
                {
                    pick_file = true;
                }
                ui.add_space(theme.space.s2);
                match &path {
                    Some(path) => {
                        ui.label(
                            RichText::new(match l {
                                Language::Vi => format!("Tệp đã chọn: {path}"),
                                Language::En => format!("Selected file: {path}"),
                            })
                            .size(theme.type_.caption)
                            .color(theme.colours.text_secondary),
                        );
                    }
                    None => {
                        widgets::hint(ui, &theme, l.pick("Chưa chọn tệp nào.", "No file selected."));
                    }
                }
                ui.add_space(theme.space.s4);
                widgets::section_title(ui, &theme, l.pick("Chú thích", "Caption"));
                let editor = egui::TextEdit::multiline(&mut self.upload_caption)
                    .id(egui::Id::unique("upload-caption"))
                    .hint_text(l.pick(
                        "Viết chú thích cho video...",
                        "Write a caption for the video...",
                    ))
                    .desired_rows(3)
                    .desired_width(380.0)
                    .margin(egui::Margin::symmetric(8, 6));
                let response = ui.add(editor);
                widgets::focus_ring(ui, &theme, &response);
                ui.add_space(theme.space.s4);
                let can_upload = !busy && path.as_deref().is_some_and(|value| !value.trim().is_empty());
                ui.add_enabled_ui(can_upload, |ui| {
                    if widgets::button(
                        ui,
                        &theme,
                        if busy {
                            l.pick("Đang đăng video...", "Uploading video...")
                        } else {
                            l.pick("Đăng video", "Upload video")
                        },
                    )
                    .clicked()
                    {
                        start_upload = true;
                    }
                });
                ui.add_space(theme.space.s3);
                if busy {
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick("Đang tải video lên TikTok...", "Uploading the video to TikTok..."),
                    );
                }
                if let Some(status) = &status {
                    widgets::hint(ui, &theme, status);
                }
                if let Some(error) = &error {
                    widgets::empty_state(
                        ui,
                        &theme,
                        l.pick("Đăng video thất bại", "Upload failed"),
                        error,
                    );
                }
                ui.add_space(theme.space.s4);
            });

        if request_login {
            self.request_login();
        }
        if pick_file {
            self.pick_upload_file();
        }
        if start_upload {
            self.submit_upload();
        }
    }

    fn item_view(&mut self, ui: &mut Ui, id: &str) {
        let theme = self.theme.clone();
        let l = self.language;
        let card = self
            .feed
            .iter()
            .chain(self.following_feed.iter())
            .chain(self.search_results.iter())
            .chain(self.profile_videos.iter())
            .find(|card| card.id == id)
            .cloned();
        match card {
            Some(card) => {
                ui.add_space(theme.space.s4);
                ui.horizontal(|ui| {
                    widgets::section_title(
                        ui,
                        &theme,
                        &match l {
                            Language::Vi => format!("Mục {}", card.id),
                            Language::En => format!("Item {}", card.id),
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::toolbar_button(ui, &theme, l.pick("Quay lại", "Back")).clicked()
                        {
                            self.back();
                        }
                    });
                });
                widgets::hint(
                    ui,
                    &theme,
                    &match l {
                        Language::Vi => format!(
                            "@{} · {}×{} · {} giây · {} lượt xem",
                            card.author_handle,
                            card.width,
                            card.height,
                            card.duration_s,
                            widgets::format_count(card.plays)
                        ),
                        Language::En => format!(
                            "@{} · {}×{} · {} s · {} plays",
                            card.author_handle,
                            card.width,
                            card.height,
                            card.duration_s,
                            widgets::format_count(card.plays)
                        ),
                    },
                );
                ui.add_space(theme.space.s3);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(220.0, 390.0), Sense::hover());
                if let Some(art) = self.art.get(&card.id) {
                    ui.painter().image(
                        art.poster.id(),
                        rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    ui.painter()
                        .rect_filled(rect, theme.radii.md, theme.colours.bg_elevated);
                }
                ui.add_space(theme.space.s3);
                ui.label(
                    RichText::new(&card.caption)
                        .size(theme.type_.caption)
                        .color(theme.colours.text_primary),
                );
                ui.add_space(theme.space.s3);
                widgets::capability_panel(
                    ui,
                    &theme,
                    l,
                    self.state(Capability::Playback),
                    l.pick(
                        "Phát video gốc (MP4 H.264)",
                        "Native video playback (H.264 MP4)",
                    ),
                    l.pick(
                        "MP4 cục bộ hoặc biến thể H.264 được chọn sẽ được giải mã bằng OpenH264; khung hình hiển thị trên sân khấu. AAC-LC được giải mã và đưa tới thiết bị xuất mặc định (hoặc null sink khi không có thiết bị); đồng hồ âm thanh điều khiển việc trình chiếu video.",
                        "A local MP4 or the selected H.264 variant decodes with OpenH264 and paints onto the stage. AAC-LC is decoded and routed to the default output device (or a null sink when headless); the audio clock drives video presentation.",
                    ),
                );
                ui.add_space(theme.space.s2);
                widgets::capability_panel(
                    ui,
                    &theme,
                    l,
                    self.state(Capability::ItemDetail),
                    l.pick("JSON chi tiết mục", "Item detail JSON"),
                    l.pick(
                        "Endpoint chi tiết có chứng thực; caption và số liệu ở trên đến từ trang đã lưu.",
                        "The detail endpoint is attested; the caption and stats above came from the saved page.",
                    ),
                );
            }
            None => {
                widgets::empty_state(
                    ui,
                    &theme,
                    l.pick("Mục không có trong fixture", "Item not in the fixture"),
                    l.pick(
                        "Chỉ hai mục For You đã phân tích tồn tại trong bản này.",
                        "Only the two parsed For You items exist in this build.",
                    ),
                );
                if widgets::button(ui, &theme, l.pick("Về Dành cho bạn", "Back to For You"))
                    .clicked()
                {
                    self.navigate(Route::ForYou);
                }
            }
        }
    }

    fn search_view(&mut self, ui: &mut Ui, query: &str) {
        let theme = self.theme.clone();
        let l = self.language;
        ui.add_space(theme.space.s4);
        widgets::section_title(ui, &theme, l.pick("Tìm kiếm", "Search"));
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.search_query)
                    .id(egui::Id::unique("search-view-query"))
                    .hint_text(l.pick("Tìm kiếm TikTok", "Search TikTok"))
                    .desired_width(320.0),
            );
            widgets::focus_ring(ui, &theme, &response);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::TextInput,
                    true,
                    l.pick("Tìm kiếm TikTok", "Search TikTok"),
                )
            });
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let query = self.search_query.trim().to_owned();
                self.navigate(Route::Search(query));
            }
            if widgets::button(ui, &theme, l.pick("Tìm", "Search")).clicked() {
                let query = self.search_query.trim().to_owned();
                self.navigate(Route::Search(query));
            }
        });
        ui.add_space(theme.space.s2);
        widgets::hint(
            ui,
            &theme,
            &match l {
                Language::Vi => format!(
                    "Truy vấn: {}",
                    if query.is_empty() { "(trống)" } else { query }
                ),
                Language::En => format!(
                    "Query: {}",
                    if query.is_empty() { "(empty)" } else { query }
                ),
            },
        );
        ui.add_space(theme.space.s3);

        let search_query = query.trim();
        if search_query.is_empty() {
            widgets::capability_panel(
                ui,
                &theme,
                l,
                self.state(Capability::SearchResults),
                l.pick("Kết quả tìm kiếm", "Search results"),
                l.pick(
                    "Nhập từ khoá rồi nhấn Tìm để tra cứu video và tài khoản TikTok bằng phiên đã đăng nhập.",
                    "Enter a keyword and press Search to look up TikTok videos and accounts with the signed-in session.",
                ),
            );
        } else if !self.signed_in {
            widgets::capability_panel(
                ui,
                &theme,
                l,
                self.state(Capability::SearchResults),
                l.pick("Kết quả tìm kiếm", "Search results"),
                l.pick(
                    "TikTok yêu cầu phiên đăng nhập cho tìm kiếm có chữ ký. Đăng nhập qua cửa sổ TikTok riêng tư để tải kết quả.",
                    "TikTok requires a signed-in session for signed search. Sign in through the isolated TikTok window to load results.",
                ),
            );
            ui.add_space(theme.space.s2);
            if widgets::login_button(
                ui,
                &theme,
                l.pick("Đăng nhập để tìm kiếm", "Sign in to search"),
                l.pick(
                    "Mở cửa sổ đăng nhập TikTok riêng tư",
                    "Open the isolated TikTok sign-in window",
                ),
            )
            .clicked()
            {
                self.request_login();
            }
        } else {
            if self.search_for.as_deref() != Some(search_query) {
                self.search_for = Some(search_query.to_owned());
                self.search_results.clear();
                self.search_users.clear();
                self.search_error = None;
                self.search_loading = true;
                self.search_requested = Some(search_query.to_owned());
            }
            widgets::section_title(ui, &theme, l.pick("Trên TikTok", "On TikTok"));
            ui.add_space(theme.space.s2);
            if self.search_loading {
                widgets::empty_state(
                    ui,
                    &theme,
                    l.pick("Đang tìm kiếm...", "Searching TikTok..."),
                    l.pick(
                        "Đang tải kết quả video và tài khoản bằng phiên đã lưu.",
                        "Loading video and account results with the saved session.",
                    ),
                );
            } else if let Some(error) = self.search_error.clone() {
                widgets::empty_state(
                    ui,
                    &theme,
                    l.pick(
                        "Không tải được kết quả tìm kiếm",
                        "Search results could not be loaded",
                    ),
                    &error,
                );
                let mut retry = false;
                ui.vertical_centered(|ui| {
                    if widgets::button(ui, &theme, l.pick("Thử lại", "Retry")).clicked() {
                        retry = true;
                    }
                });
                if retry {
                    self.retry_search(search_query);
                }
            } else {
                let cards = self.search_results.clone();
                let users = self.search_users.clone();
                if cards.is_empty() && users.is_empty() {
                    widgets::empty_state(
                        ui,
                        &theme,
                        l.pick("Không có kết quả", "No results"),
                        l.pick(
                            "TikTok không trả về video hoặc tài khoản nào cho truy vấn này.",
                            "TikTok returned no videos or accounts for this query.",
                        ),
                    );
                } else {
                    let mut open_item: Option<String> = None;
                    let mut open_profile: Option<String> = None;
                    egui::ScrollArea::vertical()
                        .id_salt("search-results-scroll")
                        .max_height(360.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            for card in &cards {
                                if search_item_row_widget(ui, &theme, l, card)
                                    && !card.id.trim().is_empty()
                                {
                                    open_item = Some(card.id.clone());
                                }
                            }
                            for user in &users {
                                if search_user_row_widget(ui, &theme, l, user) {
                                    let handle = user.unique_id.trim().trim_start_matches('@');
                                    if !handle.is_empty() {
                                        open_profile = Some(handle.to_owned());
                                    }
                                }
                            }
                        });
                    if let Some(id) = open_item {
                        self.navigate(Route::Item(id));
                    } else if let Some(handle) = open_profile {
                        self.navigate(Route::Profile(handle));
                    }
                }
            }
        }
        ui.add_space(theme.space.s3);

        widgets::section_title(
            ui,
            &theme,
            l.pick("Trong thư viện cục bộ", "In your local library"),
        );
        widgets::hint(
            ui,
            &theme,
            l.pick(
                "Tìm ngay trên các mục đã lưu, đã thích, đã xem và đã cache trên thiết bị này.",
                "Searches items saved, liked, viewed and cached on this device.",
            ),
        );
        ui.add_space(theme.space.s2);
        let local = if self.local_search_query == query {
            self.local_search_results.clone()
        } else {
            Vec::new()
        };
        if local.is_empty() {
            widgets::hint(
                ui,
                &theme,
                l.pick(
                    "Không có mục cục bộ nào khớp truy vấn này.",
                    "No local library items match this query.",
                ),
            );
        } else {
            let mut open: Option<FeedCard> = None;
            egui::ScrollArea::vertical()
                .id_salt("local-search-scroll")
                .max_height(240.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for item in &local {
                        let date = item.last_viewed_at.or(item.saved_at).or(item.cached_at);
                        let (clicked, _) = library_row_widget(ui, &theme, l, item, None, date);
                        if clicked {
                            open = Some(item.card.clone());
                        }
                    }
                });
            if let Some(card) = open {
                self.open_library_item(&card);
            }
        }
        ui.add_space(theme.space.s3);
        if !self.suggestions.is_empty() {
            widgets::section_title(ui, &theme, l.pick("Thịnh hành", "Trending"));
            widgets::hint(
                ui,
                &theme,
                l.pick(
                    "Gợi ý công khai từ endpoint suggest, không cá nhân hoá. Chọn một gợi ý để điền truy vấn.",
                    "Public suggestions from the suggest endpoint, not personalised. Pick one to fill the query.",
                ),
            );
            ui.add_space(theme.space.s2);
            let mut chosen: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("suggestions-scroll")
                .max_height(240.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for suggestion in &self.suggestions {
                        if widgets::button(ui, &theme, &suggestion.word).clicked() {
                            chosen = Some(suggestion.word.clone());
                        }
                    }
                });
            if let Some(word) = chosen {
                self.search_query = word.clone();
                self.navigate(Route::Search(word));
            }
        } else if let Some(error) = &self.suggestions_error {
            widgets::capability_panel(
                ui,
                &theme,
                l,
                self.state(Capability::SearchSuggestions),
                l.pick("Gợi ý", "Suggestions"),
                error,
            );
        } else {
            widgets::capability_panel(
                ui,
                &theme,
                l,
                self.state(Capability::SearchSuggestions),
                l.pick("Gợi ý", "Suggestions"),
                l.pick(
                    "Endpoint gợi ý công khai bỏ qua từ khoá. Gợi ý được gắn nhãn 'Trending', không cá nhân hoá.",
                    "The public suggest endpoint ignores the keyword. Suggestions are labelled 'Trending', not personalised.",
                ),
            );
        }
    }

    fn saved_view(&mut self, ui: &mut Ui) {
        let theme = self.theme.clone();
        let l = self.language;
        egui::ScrollArea::vertical()
            .id_salt("saved-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(theme.space.s4);
                widgets::section_title(ui, &theme, l.route_title(&Route::Saved));
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Thư viện cục bộ trên thiết bị này: đã lưu, đã thích và lịch sử xem. Không cần phiên, không đồng bộ máy chủ.",
                        "Local library on this device: saved, liked and watch history. No session, no server sync.",
                    ),
                );
                ui.add_space(theme.space.s4);

                widgets::section_title(
                    ui,
                    &theme,
                    &match l {
                        Language::Vi => format!("Đã lưu ({})", self.library_saved.len()),
                        Language::En => format!("Saved ({})", self.library_saved.len()),
                    },
                );
                if self.library_saved.is_empty() {
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick(
                            "Chưa lưu video nào trên thiết bị này.",
                            "No videos saved on this device yet.",
                        ),
                    );
                } else {
                    let items = self.library_saved.clone();
                    let mut open: Option<FeedCard> = None;
                    let mut unsave: Option<FeedCard> = None;
                    for item in &items {
                        let date = item.saved_at.or(item.cached_at);
                        let (clicked, action) = library_row_widget(
                            ui,
                            &theme,
                            l,
                            item,
                            Some(l.pick("Bỏ lưu", "Unsave")),
                            date,
                        );
                        if action {
                            unsave = Some(item.card.clone());
                        } else if clicked {
                            open = Some(item.card.clone());
                        }
                        ui.add_space(6.0);
                    }
                    if let Some(card) = unsave {
                        self.set_bookmarked_on(card, false);
                    }
                    if let Some(card) = open {
                        self.open_library_item(&card);
                    }
                }
                ui.add_space(theme.space.s4);

                widgets::section_title(
                    ui,
                    &theme,
                    &match l {
                        Language::Vi => format!("Đã thích ({})", self.library_liked.len()),
                        Language::En => format!("Liked ({})", self.library_liked.len()),
                    },
                );
                if self.library_liked.is_empty() {
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick(
                            "Chưa thích video nào trên thiết bị này.",
                            "No videos liked on this device yet.",
                        ),
                    );
                } else {
                    let items = self.library_liked.clone();
                    let mut open: Option<FeedCard> = None;
                    let mut unlike: Option<FeedCard> = None;
                    for item in &items {
                        let (clicked, action) = library_row_widget(
                            ui,
                            &theme,
                            l,
                            item,
                            Some(l.pick("Bỏ thích", "Unlike")),
                            item.saved_at,
                        );
                        if action {
                            unlike = Some(item.card.clone());
                        } else if clicked {
                            open = Some(item.card.clone());
                        }
                        ui.add_space(6.0);
                    }
                    if let Some(card) = unlike {
                        self.set_liked_on(card, false);
                    }
                    if let Some(card) = open {
                        self.open_library_item(&card);
                    }
                }
                ui.add_space(theme.space.s4);

                let mut clear_history = false;
                ui.horizontal(|ui| {
                    widgets::section_title(
                        ui,
                        &theme,
                        &match l {
                            Language::Vi => format!("Lịch sử xem ({})", self.library_history.len()),
                            Language::En => format!("Watch history ({})", self.library_history.len()),
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::toolbar_button(
                            ui,
                            &theme,
                            l.pick("Xóa lịch sử", "Clear history"),
                        )
                        .clicked()
                        {
                            clear_history = true;
                        }
                    });
                });
                if self.library_history.is_empty() {
                    widgets::hint(
                        ui,
                        &theme,
                        l.pick(
                            "Chưa có lịch sử xem trên thiết bị này.",
                            "No watch history on this device yet.",
                        ),
                    );
                } else {
                    let items = self.library_history.clone();
                    let mut open: Option<FeedCard> = None;
                    for item in &items {
                        let date = item.last_viewed_at.or(item.saved_at);
                        let (clicked, _) =
                            library_row_widget(ui, &theme, l, item, None, date);
                        if clicked {
                            open = Some(item.card.clone());
                        }
                        ui.add_space(6.0);
                    }
                    if let Some(card) = open {
                        self.open_library_item(&card);
                    }
                }
                if clear_history {
                    self.clear_local_history();
                }
                ui.add_space(theme.space.s6);
            });
    }

    fn clear_local_history(&mut self) {
        self.library_history.clear();
        self.status_message = Some(
            self.language
                .pick(
                    "Đã xóa lịch sử xem trên thiết bị",
                    "Watch history cleared on this device",
                )
                .to_owned(),
        );
        self.pending_library.push(LibraryIntent::ClearHistory);
    }

    fn shortcuts_overlay(&mut self, ui: &mut Ui) {
        if !self.shortcuts_open {
            return;
        }
        let theme = self.theme.clone();
        let l = self.language;
        let screen = ui.ctx().content_rect();
        let panel = Rect::from_center_size(
            screen.center(),
            Vec2::new(
                520.0_f32.min((screen.width() - 32.0).max(240.0)),
                560.0_f32.min((screen.height() - 32.0).max(240.0)),
            ),
        );
        let mut close = false;
        egui::Area::new(egui::Id::unique("shortcuts-overlay"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ui.ctx(), |ui| {
                let (backdrop, backdrop_response) =
                    ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(backdrop, 0, Color32::from_black_alpha(150));
                if backdrop_response.clicked()
                    && backdrop_response
                        .interact_pointer_pos()
                        .is_some_and(|pos| !panel.contains(pos))
                {
                    close = true;
                }
                widgets::soft_shadow(ui.painter(), panel, theme.radii.lg);
                glass::paint_solid(
                    ui.painter(),
                    panel,
                    theme.radii.lg,
                    color::mix(theme.colours.bg_elevated, theme.colours.bg_base, 0.15),
                );
                let inner = panel.shrink(20.0);
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(inner)
                        .layout(Layout::top_down(Align::Min)),
                    |ui| {
                        ui.set_clip_rect(inner);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        ui.horizontal(|ui| {
                            widgets::section_title(
                                ui,
                                &theme,
                                l.pick("Phím tắt", "Keyboard shortcuts"),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if widgets::icon_button(
                                    ui,
                                    &theme,
                                    widgets::Icon::Close,
                                    l.pick("Đóng bảng phím tắt", "Close shortcuts"),
                                )
                                .clicked()
                                {
                                    close = true;
                                }
                            });
                        });
                        widgets::hint(
                            ui,
                            &theme,
                            l.pick("Nhấn ? hoặc Esc để đóng", "Press ? or Esc to close"),
                        );
                        ui.add_space(2.0);
                        let rows: [(&str, &str); 14] = [
                            ("Space", l.pick("Phát / tạm dừng", "Play / pause")),
                            (
                                "↑ / ↓ hoặc J / K",
                                l.pick("Mục trước / mục sau", "Previous / next item"),
                            ),
                            (
                                "← / →",
                                l.pick("Lùi / tiến 5 giây", "Seek back / forward 5 s"),
                            ),
                            ("M", l.pick("Tắt / bật tiếng", "Mute / unmute")),
                            (
                                "L",
                                l.pick("Thích / bỏ thích (cục bộ)", "Like / unlike (local)"),
                            ),
                            ("C", l.pick("Mở / đóng bình luận", "Toggle comments")),
                            ("H", l.pick("Ẩn / hiện chữ", "Hide / show text")),
                            ("F", l.pick("Toàn màn hình", "Fullscreen")),
                            (
                                "?",
                                l.pick("Mở / đóng bảng phím tắt", "Open / close this help"),
                            ),
                            (
                                "Alt+← / Alt+→",
                                l.pick("Quay lại / tiến tới", "Back / forward"),
                            ),
                            ("G", l.pick("Thư viện token", "Token gallery")),
                            ("Ctrl+K", l.pick("Tập trung ô tìm kiếm", "Focus search")),
                            (
                                "Esc",
                                l.pick("Đóng bình luận / trạng thái", "Close comments / status"),
                            ),
                            ("Tab", l.pick("Chuyển tiêu điểm", "Move focus")),
                        ];
                        for (key, description) in rows {
                            ui.horizontal(|ui| {
                                ui.set_min_height(23.0);
                                widgets::keycap(ui, &theme, key);
                                ui.label(
                                    RichText::new(description)
                                        .font(crate::theme::font(theme.type_.body))
                                        .color(theme.colours.text_primary),
                                );
                            });
                        }
                    },
                );
            });
        if close {
            self.shortcuts_open = false;
        }
    }

    fn settings_view(&mut self, ui: &mut Ui) {
        let theme = self.theme.clone();
        let l = self.language;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(theme.space.s4);
                widgets::section_title(ui, &theme, l.pick("Cài đặt", "Settings"));
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Cài đặt giao diện, phiên TikTok và bộ nhớ đệm media trên thiết bị này.",
                        "Appearance, the TikTok session and the media cache on this device.",
                    ),
                );
                ui.add_space(theme.space.s4);

                widgets::section_title(ui, &theme, l.pick("Giao diện", "Appearance"));
                ui.horizontal(|ui| {
                    let dark_label = match (l, theme.mode.is_dark()) {
                        (Language::Vi, true) => "Tối (đang dùng)",
                        (Language::Vi, false) => "Tối",
                        (Language::En, true) => "Dark (active)",
                        (Language::En, false) => "Dark",
                    };
                    let light_label = match (l, theme.mode.is_dark()) {
                        (Language::Vi, true) => "Sáng",
                        (Language::Vi, false) => "Sáng (đang dùng)",
                        (Language::En, true) => "Light",
                        (Language::En, false) => "Light (active)",
                    };
                    if widgets::button(ui, &theme, dark_label).clicked() {
                        self.set_theme(ThemeMode::Dark);
                    }
                    if widgets::button(ui, &theme, light_label).clicked() {
                        self.set_theme(ThemeMode::Light);
                    }
                    if widgets::button(
                        ui,
                        &theme,
                        format!("{}: {}", l.pick("Điều hướng", "Nav"), self.nav.label()),
                    )
                    .clicked()
                    {
                        self.nav = self.nav.next();
                    }
                });
                ui.add_space(theme.space.s2);
                let vi_label = match l {
                    Language::Vi => "Tiếng Việt (đang dùng)",
                    Language::En => "Tiếng Việt",
                };
                let en_label = match l {
                    Language::Vi => "English",
                    Language::En => "English (active)",
                };
                ui.horizontal(|ui| {
                    if widgets::button(ui, &theme, vi_label).clicked() {
                        self.set_language(Language::Vi);
                    }
                    if widgets::button(ui, &theme, en_label).clicked() {
                        self.set_language(Language::En);
                    }
                });
                ui.add_space(theme.space.s2);
                let mut glass = theme.glass.enabled;
                if ui
                    .checkbox(
                        &mut glass,
                        l.pick(
                            "Hiệu ứng kính (dùng nền đặc khi tắt)",
                            "Glass panels (solid fallback when off)",
                        ),
                    )
                    .changed()
                {
                    self.set_glass_enabled(glass);
                }
                let mut reduced = theme.reduced_motion;
                if ui
                    .checkbox(
                        &mut reduced,
                        l.pick(
                            "Giảm chuyển động (snap nhảy, tint môi trường nhảy)",
                            "Reduced motion (snap jumps, ambient tint jumps)",
                        ),
                    )
                    .changed()
                {
                    self.set_reduced_motion(reduced);
                }
                ui.add_space(theme.space.s2);
                if widgets::button(
                    ui,
                    &theme,
                    l.pick("Mở thư viện token", "Open the token gallery"),
                )
                .clicked()
                {
                    self.navigate(Route::Gallery);
                }
                ui.add_space(theme.space.s4);

                widgets::section_title(ui, &theme, l.pick("Phiên", "Session"));
                ui.horizontal(|ui| {
                    let session_bg = color::mix(
                        theme.colours.bg_elevated,
                        if self.signed_in {
                            theme.colours.success
                        } else {
                            theme.colours.text_secondary
                        },
                        0.18,
                    );
                    let _ = widgets::pill(
                        ui,
                        &theme,
                        if self.signed_in {
                            l.pick("Đã đăng nhập", "Signed in")
                        } else {
                            l.pick("Ẩn danh", "Anonymous")
                        },
                        color::readable_text(session_bg),
                        session_bg,
                    );
                    let cookie_bg = color::mix(
                        theme.colours.bg_elevated,
                        theme.colours.accent_brand,
                        0.18,
                    );
                    let _ = widgets::pill(
                        ui,
                        &theme,
                        l.pick("Cookie SQLite cục bộ", "Local SQLite cookies"),
                        color::readable_text(cookie_bg),
                        cookie_bg,
                    );
                });
                widgets::hint(
                    ui,
                    &theme,
                    if self.signed_in {
                        l.pick(
                            "Phiên đã đăng nhập được lưu trong SQLite cục bộ. Đăng xuất xóa cookie và quay lại chế độ ẩn danh.",
                            "The signed-in session is stored in local SQLite. Signing out removes the cookies and returns to anonymous mode.",
                        )
                    } else {
                        l.pick(
                            "Duyệt ẩn danh hoạt động. Đăng nhập mở cửa sổ WebView2 riêng tư trên tiktok.com; client không thu thập mật khẩu và chỉ lưu cookie phiên sau khi bạn đăng nhập.",
                            "Anonymous browsing works. Signing in opens an isolated WebView2 window on tiktok.com; the client never collects passwords and stores only the session cookies after you sign in.",
                        )
                    },
                );
                ui.add_space(theme.space.s2);
                widgets::capability_panel(
                    ui,
                    &theme,
                    l,
                    self.state(Capability::SignedInSession),
                    if self.signed_in {
                        l.pick(
                            "Phiên đã lưu trên thiết bị",
                            "Session persisted on this device",
                        )
                    } else {
                        l.pick(
                            "Đăng nhập bằng cửa sổ riêng tư",
                            "Sign in through the isolated window",
                        )
                    },
                    if self.signed_in {
                        l.pick(
                            "Following, like, theo dõi, bình luận và đăng video dùng cookie phiên này.",
                            "Following, likes, follows, comments and uploads use this session.",
                        )
                    } else {
                        l.pick(
                            "Mở cửa sổ WebView2 riêng tư từ nút Đăng nhập; cookie phiên được lưu vào SQLite cục bộ.",
                            "Open the isolated WebView2 window from the Log in button; session cookies are saved to local SQLite.",
                        )
                    },
                );
                ui.add_space(theme.space.s4);

                widgets::section_title(ui, &theme, l.pick("Dữ liệu và nền tảng", "Data and platform"));
                if let Some(path) = &self.environment.data_dir {
                    ui.label(
                        RichText::new(match l {
                            Language::Vi => format!("Dữ liệu ứng dụng: {path}"),
                            Language::En => format!("App data: {path}"),
                        })
                        .family(egui::FontFamily::Monospace)
                        .size(11.0)
                        .color(theme.colours.text_secondary),
                    );
                }
                if let Some(fixture) = &self.environment.fixture {
                    ui.label(
                        RichText::new(format!("Fixture: {fixture}"))
                            .family(egui::FontFamily::Monospace)
                            .size(11.0)
                            .color(theme.colours.text_secondary),
                    );
                }
                if let Some(source) = &self.environment.source {
                    ui.label(
                        RichText::new(match l {
                            Language::Vi => format!("Nguồn dữ liệu: {source}"),
                            Language::En => format!("Data source: {source}"),
                        })
                        .size(12.0)
                        .color(theme.colours.text_secondary),
                    );
                }
                if let Some(instance) = &self.environment.instance {
                    ui.label(
                        RichText::new(match l {
                            Language::Vi => format!("Một phiên bản: {instance}"),
                            Language::En => format!("Single instance: {instance}"),
                        })
                        .size(11.0)
                        .color(theme.colours.text_secondary),
                    );
                }
                ui.add_space(theme.space.s4);
                widgets::section_title(ui, &theme, l.pick("Bộ nhớ đệm media", "Media cache"));
                match self.cache_status {
                    Some(status) => {
                        ui.label(
                            RichText::new(match l {
                                Language::Vi => format!(
                                    "{} mục · {:.1} / {:.0} MiB",
                                    status.entries,
                                    mib(status.bytes),
                                    mib(status.budget)
                                ),
                                Language::En => format!(
                                    "{} items · {:.1} / {:.0} MiB",
                                    status.entries,
                                    mib(status.bytes),
                                    mib(status.budget)
                                ),
                            })
                            .size(12.0)
                            .color(theme.colours.text_secondary),
                        );
                    }
                    None => {
                        ui.label(
                            RichText::new(l.pick(
                                "Không có bộ nhớ đệm trên đĩa trong phiên này.",
                                "No on-disk media cache in this session.",
                            ))
                            .size(12.0)
                            .color(theme.colours.text_secondary),
                        );
                    }
                }
                if widgets::button(
                    ui,
                    &theme,
                    l.pick("Xóa bộ nhớ đệm media", "Clear media cache"),
                )
                .clicked()
                {
                    self.request_cache_clear();
                }
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Clip đã tải nằm trong hạn mức đã đặt; mục cũ nhất bị xóa trước. Xóa sẽ gỡ cả tệp trên đĩa.",
                        "Downloaded clips stay inside the configured budget and the oldest entries are evicted first. Clearing removes the files on disk.",
                    ),
                );
                ui.add_space(theme.space.s2);
                let response =
                    widgets::button(ui, &theme, l.pick("Mở trên tiktok.com", "Open on tiktok.com"));
                response.on_hover_text(l.pick(
                    "Helper nền tảng tồn tại, nhưng shell không mở trình duyệt hoặc điều hướng trực tiếp từ đây.",
                    "The platform helper exists, but the shell does not open a browser or navigate live from here.",
                ));
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Bị tắt trong shell. platform::browser_command() được kiểm thử mà không mở trang.",
                        "Disabled in the shell. platform::browser_command() is tested without opening a page.",
                    ),
                );
                ui.add_space(theme.space.s4);

                widgets::section_title(ui, &theme, l.pick("Ranh giới", "Boundaries"));
                for (state, title, body) in [
                    (
                        self.state(Capability::FeedSample),
                        l.pick("Đọc công khai + fixture", "Public reads + fixtures"),
                        l.pick(
                            "Mặc định đọc trực tiếp các endpoint công khai ẩn danh và báo lỗi kết nối khi không có mạng hoặc edge chặn; --offline/--fixture là cách tường minh để đọc fixture. Phân trang For You ký request bằng SDK web công khai của TikTok trong QuickJS; không có phiên đăng nhập.",
                            "By default the client reads public anonymous endpoints live and reports a connection error when offline or the edge blocks; --offline/--fixture explicitly read fixtures. For You pagination signs requests with TikTok's public web SDK in QuickJS; there is no signed-in session.",
                        ),
                    ),
                    (
                        self.state(Capability::Playback),
                        l.pick("Khung video gốc", "Native video frames"),
                        l.pick(
                            "OpenH264 giải mã H.264 trong tiến trình; khung hình thật thay poster khi có luồng. AAC-LC, HE-AAC và HE-AACv2 được giải mã và phát ra thiết bị xuất, với null sink làm phương án dự phòng.",
                            "OpenH264 decodes H.264 in-process and real frames replace the poster when a stream is available. AAC-LC, HE-AAC and HE-AACv2 are decoded and sent to the host output, with a null sink as the fallback.",
                        ),
                    ),
                    (
                        self.state(Capability::FeedPagination),
                        l.pick("Ký request For You", "For You request signing"),
                        l.pick(
                            "Client chạy webmssdk.js công khai của TikTok trong QuickJS để ký request For You và các thao tác có phiên. Client không giải CAPTCHA và không vượt giới hạn tần suất.",
                            "The client runs TikTok's public webmssdk.js in QuickJS to sign For You and signed-in requests. It does not solve a CAPTCHA or bypass a rate limit.",
                        ),
                    ),
                    (
                        self.state(Capability::WebViewLogin),
                        l.pick("Đăng nhập WebView riêng tư", "Isolated WebView sign-in"),
                        l.pick(
                            "Cửa sổ WebView2/WebKit riêng dùng thư mục dữ liệu tách biệt; cookie phiên được lưu cục bộ. Client không thu thập mật khẩu.",
                            "The isolated WebView2/WebKit window uses a separate data directory; session cookies are stored locally. The client never collects passwords.",
                        ),
                    ),
                ] {
                    widgets::capability_panel(ui, &theme, l, state, title, body);
                    ui.add_space(theme.space.s2);
                }
                ui.add_space(theme.space.s6);
            });
    }

    fn not_found_view(&mut self, ui: &mut Ui) {
        let theme = self.theme.clone();
        let l = self.language;
        widgets::empty_state(
            ui,
            &theme,
            l.pick("Không tìm thấy route", "Route not found"),
            l.pick(
                "Đường dẫn không xác định trong ứng dụng trở thành 404. Không panic và không fetch.",
                "Unknown in-app paths become 404. They do not panic and they do not fetch.",
            ),
        );
        if widgets::button(ui, &theme, l.pick("Về Dành cho bạn", "Go to For You")).clicked() {
            self.navigate(Route::ForYou);
        }
    }
}

impl std::fmt::Debug for Shell {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Shell")
            .field("route", &self.route)
            .field("nav", &self.nav)
            .field("feed_len", &self.feed.len())
            .field("history_len", &self.history.len())
            .field("glass", &self.last_glass)
            .finish()
    }
}

/// A tiny helper for the gallery/tests: the six state copies in one array.
pub fn state_examples() -> [CapabilityState; 6] {
    [
        CapabilityState::Available,
        CapabilityState::Sample("sample"),
        CapabilityState::Gated(tiktok_core::Barrier::Attestation),
        CapabilityState::Unverified("unverified"),
        CapabilityState::Unavailable("unavailable"),
        CapabilityState::Empty("empty"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, RawInput};
    use std::collections::HashSet;

    fn card(id: &str, handle: &str) -> FeedCard {
        FeedCard {
            id: id.to_owned(),
            author_handle: handle.to_owned(),
            author_name: handle.to_owned(),
            caption: "a fixture caption".to_owned(),
            hashtags: vec!["fixture".to_owned()],
            music: Some("original sound".to_owned()),
            likes: 1_200,
            comments: 34,
            shares: 5,
            plays: 9_000,
            duration_s: 6,
            width: 576,
            height: 1024,
            published: Some("12/08/2026".to_owned()),
        }
    }

    fn feed() -> Vec<FeedCard> {
        vec![
            card("7697248772358769938", "alice"),
            card("7693113599358864647", "bob"),
        ]
    }

    fn screen() -> Rect {
        Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))
    }

    fn event_modifiers(events: &[Event]) -> Modifiers {
        events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn frame(context: &egui::Context, shell: &mut Shell, time: f64, mut events: Vec<Event>) {
        if !events.is_empty() {
            let modifiers = event_modifiers(&events);
            events.insert(0, Event::ModifiersChanged(modifiers));
        }
        let raw = RawInput {
            screen_rect: Some(screen()),
            time: Some(time),
            focused: true,
            events,
            ..Default::default()
        };
        let mut output = context.run_ui(raw, |ui| shell.ui(ui));
        // A test has no painter, so acknowledge the texture uploads instead of
        // letting the delta drop (which is a debug assertion in epaint).
        output.textures_delta.clear();
    }

    fn shape_text(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(text) => {
                out.push_str(&text.galley.job.text);
                out.push('\n');
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    shape_text(shape, out);
                }
            }
            _ => {}
        }
    }

    fn frame_text(context: &egui::Context, shell: &mut Shell, time: f64) -> String {
        let raw = RawInput {
            screen_rect: Some(screen()),
            time: Some(time),
            focused: true,
            ..Default::default()
        };
        let mut output = context.run_ui(raw, |ui| shell.ui(ui));
        output.textures_delta.clear();
        let mut text = String::new();
        for clipped in &output.shapes {
            shape_text(&clipped.shape, &mut text);
        }
        text
    }

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn clock_pads_minutes_and_seconds() {
        assert_eq!(clock(0), "00:00");
        assert_eq!(clock(6), "00:06");
        assert_eq!(clock(521), "08:41");
    }

    #[test]
    fn header_events_navigate_or_explain_the_phase_gate() {
        let mut shell = Shell::new(feed());
        shell.apply_header_event(HeaderEvent::Search("cat".to_owned()));
        assert_eq!(shell.route, Route::Search("cat".to_owned()));

        shell.apply_header_event(HeaderEvent::Upload);
        assert_eq!(shell.route, Route::Upload);

        shell.apply_header_event(HeaderEvent::Gated(HeaderAction::Notifications));
        let message = shell.status_message.as_deref().unwrap_or_default();
        assert!(message.contains("chưa khả dụng"), "{message}");

        shell.apply_header_event(HeaderEvent::Login);
        assert!(shell.take_login_request());
        shell.set_signed_in(true);
        shell.apply_header_event(HeaderEvent::Logout);
        assert!(shell.take_logout_request());
    }

    #[test]
    fn tab_reaches_many_distinct_controls_without_getting_stuck() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        frame(&context, &mut shell, 0.0, Vec::new());

        let mut seen = HashSet::new();
        for step in 1..=64 {
            frame(
                &context,
                &mut shell,
                step as f64 / 60.0,
                vec![press(Key::Tab, Modifiers::NONE)],
            );
            if let Some(id) = context.memory(|memory| memory.focused()) {
                seen.insert(id);
            }
        }

        assert!(
            seen.len() >= 10,
            "Tab reached only {} distinct controls; keyboard navigation is stuck",
            seen.len()
        );
    }

    #[test]
    fn the_feed_never_draws_more_than_four_blurred_panels() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.comments_open = true;

        for step in 0..12 {
            frame(&context, &mut shell, step as f64 / 60.0, Vec::new());
        }

        let (used, fallbacks) = shell.last_glass();
        assert!(used <= 4, "drew {used} blurred panels, cap is 4");
        assert!(
            fallbacks >= 1,
            "the comments drawer should be the deliberate solid fallback"
        );
    }

    #[test]
    fn j_and_k_move_one_item_and_respect_the_cooldown() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        frame(&context, &mut shell, 0.0, Vec::new());

        frame(
            &context,
            &mut shell,
            0.1,
            vec![press(Key::J, Modifiers::NONE)],
        );
        assert_eq!(shell.pager.target(), 1);

        // Too soon: still inside the 48 ms cooldown.
        frame(
            &context,
            &mut shell,
            0.12,
            vec![press(Key::J, Modifiers::NONE)],
        );
        assert_eq!(shell.pager.target(), 1);

        frame(
            &context,
            &mut shell,
            0.4,
            vec![press(Key::K, Modifiers::NONE)],
        );
        assert_eq!(shell.pager.target(), 0);
    }

    #[test]
    fn history_back_and_forward_restore_routes() {
        let mut shell = Shell::new(feed());
        shell.navigate(Route::Gallery);
        shell.navigate(Route::Settings);
        assert_eq!(shell.history_len(), 3);

        assert!(shell.back());
        assert_eq!(shell.route, Route::Gallery);
        assert!(shell.forward());
        assert_eq!(shell.route, Route::Settings);
        assert!(!shell.forward());
    }

    #[test]
    fn every_route_renders_offline_without_panicking() {
        let routes = [
            Route::ForYou,
            Route::Explore,
            Route::Following,
            Route::Profile("alice".to_owned()),
            Route::Item("7697248772358769938".to_owned()),
            Route::Search("cat".to_owned()),
            Route::Gallery,
            Route::Settings,
            Route::Upload,
            Route::NotFound,
        ];

        for route in routes {
            let context = egui::Context::default();
            let mut shell = Shell::new(feed());
            shell.navigate(route.clone());
            for step in 0..3 {
                frame(&context, &mut shell, step as f64 / 60.0, Vec::new());
            }
            assert_eq!(shell.route, route);
        }
    }

    #[test]
    fn real_poster_override_derives_accent_and_clears_on_new_feed() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        assert!(!shell.set_card_poster("7697248772358769938", 0, 4, vec![0; 0]));
        let warm = [255, 80, 40, 255].repeat(16);
        assert!(shell.set_card_poster("7697248772358769938", 4, 4, warm));
        frame(&context, &mut shell, 0.0, Vec::new());
        let art = shell
            .art
            .get("7697248772358769938")
            .expect("real poster texture");
        let l = color::luma(art.accent);
        assert!((90..=200).contains(&l), "accent luma {l}");
        shell.set_feed(feed());
        assert!(shell.posters.is_empty());
        assert!(shell.art.is_empty());
        frame(&context, &mut shell, 0.1, Vec::new());
        assert!(shell.art.contains_key("7697248772358769938"));
    }

    #[test]
    fn comments_drawer_renders_real_thread_and_error_states() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.comments_open = true;
        shell.set_comment_thread(CommentThread {
            item_id: "7697248772358769938".to_owned(),
            total: 2_424,
            comments: vec![CommentView {
                author: "fixture_author".to_owned(),
                text: "real public comment text".to_owned(),
                likes: 12,
                replies: 3,
            }],
        });
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("@fixture_author"), "{text}");
        assert!(text.contains("real public comment text"), "{text}");

        shell.comment_thread = None;
        shell.set_comments_error("Bị chặn bởi kiểm tra WAF (HTTP 403)");
        let text = frame_text(&context, &mut shell, 0.1);
        assert!(text.contains("Bị chặn bởi kiểm tra WAF"), "{text}");
        assert!(text.contains("Không tải được bình luận"), "{text}");
    }

    #[test]
    fn comments_request_on_demand_per_item_and_retry_after_failure() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        shell.comments_open = true;

        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Loading comments..."), "{text}");
        assert_eq!(
            shell.take_comment_request().as_deref(),
            Some("7697248772358769938")
        );
        assert!(shell.take_comment_request().is_none());

        // Still loading: the request is not queued twice.
        let text = frame_text(&context, &mut shell, 0.02);
        assert!(text.contains("Loading comments..."), "{text}");
        assert!(shell.take_comment_request().is_none());

        shell.set_comment_thread(CommentThread {
            item_id: "7697248772358769938".to_owned(),
            total: 2,
            comments: vec![CommentView {
                author: "first_author".to_owned(),
                text: "first item comment".to_owned(),
                likes: 1,
                replies: 0,
            }],
        });
        let text = frame_text(&context, &mut shell, 0.04);
        assert!(text.contains("@first_author"), "{text}");
        assert!(text.contains("first item comment"), "{text}");
        assert!(shell.take_comment_request().is_none());

        // Switching the active item clears the previous thread and queues the
        // new item's own on-demand request.
        shell.pager.jump_to(1);
        let text = frame_text(&context, &mut shell, 0.06);
        assert!(text.contains("Loading comments..."), "{text}");
        assert!(!text.contains("first item comment"), "{text}");
        assert_eq!(
            shell.take_comment_request().as_deref(),
            Some("7693113599358864647")
        );

        shell.fail_comments_for("7693113599358864647", "comments blocked by edge");
        let text = frame_text(&context, &mut shell, 0.08);
        assert!(text.contains("Comments could not be loaded"), "{text}");
        assert!(text.contains("comments blocked by edge"), "{text}");
        assert!(text.contains("Retry"), "{text}");
        assert!(shell.take_comment_request().is_none());

        shell.retry_comments("7693113599358864647");
        let text = frame_text(&context, &mut shell, 0.10);
        assert!(text.contains("Loading comments..."), "{text}");
        assert_eq!(
            shell.take_comment_request().as_deref(),
            Some("7693113599358864647")
        );

        shell.set_comment_thread(CommentThread {
            item_id: "7693113599358864647".to_owned(),
            total: 1,
            comments: vec![CommentView {
                author: "second_author".to_owned(),
                text: "second item comment".to_owned(),
                likes: 2,
                replies: 1,
            }],
        });
        let text = frame_text(&context, &mut shell, 0.12);
        assert!(text.contains("@second_author"), "{text}");
        assert!(text.contains("second item comment"), "{text}");
    }

    #[test]
    fn comments_drawer_handles_missing_item_id_without_requesting() {
        let context = egui::Context::default();
        let mut shell = Shell::new(vec![card("", "nobody")]);
        shell.set_language(Language::En);
        shell.comments_open = true;
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Item id is missing"), "{text}");
        assert!(shell.take_comment_request().is_none());
    }

    fn playback_snapshot(
        id: &str,
        position_s: f64,
        duration_s: f64,
        playing: bool,
    ) -> PlaybackUiSnapshot {
        PlaybackUiSnapshot {
            item_id: id.to_owned(),
            position_s,
            duration_s,
            playing,
            ended: false,
            buffering: false,
            width: 1080,
            height: 1920,
            decoded_frames: 1,
            dropped_frames: 0,
            queue_len: 0,
            max_queue: 8,
            audio: Some(PlaybackAudioUi {
                codec: "AAC-LC".to_owned(),
                sample_rate_hz: 44_100,
                channels: 2,
                output: "device".to_owned(),
                master_clock: true,
                latency_ms: 12.0,
                underruns: 0,
                pcm_frames: 132_300,
                error: None,
            }),
            source: None,
            audio_error: None,
            error: None,
            preview_pending: false,
            background_pending: false,
        }
    }

    fn frame_with_text(
        context: &egui::Context,
        shell: &mut Shell,
        time: f64,
        mut events: Vec<Event>,
    ) -> String {
        if !events.is_empty() {
            let modifiers = event_modifiers(&events);
            events.insert(0, Event::ModifiersChanged(modifiers));
        }
        let raw = RawInput {
            screen_rect: Some(screen()),
            time: Some(time),
            focused: true,
            events,
            ..Default::default()
        };
        let mut output = context.run_ui(raw, |ui| shell.ui(ui));
        output.textures_delta.clear();
        let mut text = String::new();
        for clipped in &output.shapes {
            shape_text(&clipped.shape, &mut text);
        }
        text
    }

    fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn decoded_video_frame_uploads_paints_and_drives_the_external_clock() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        let id = "7697248772358769938";
        shell.set_playback_ui(Some(playback_snapshot(id, 1.5, 3.066, true)));
        assert!(!shell.set_card_video_frame(id, 0, 4, vec![0; 0], 0));
        let first = [10, 20, 30, 255].repeat(16);
        assert!(shell.set_card_video_frame(id, 4, 4, first, 1500));
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("00:01 / 00:03"), "{text}");
        assert!(shell.video_pending.is_empty());
        assert_eq!(shell.video_frame_pts_ms(id), Some(1500));
        assert!(shell.art.contains_key(id));

        // A second frame updates the same texture handle in place.
        let texture_id = shell
            .video_frames
            .get(id)
            .expect("uploaded frame")
            .texture
            .id();
        let second = [200, 100, 50, 255].repeat(16);
        assert!(shell.set_card_video_frame(id, 4, 4, second, 1533));
        let text = frame_text(&context, &mut shell, 0.01);
        assert!(text.contains("00:01 / 00:03"), "{text}");
        assert_eq!(shell.video_frame_pts_ms(id), Some(1533));
        assert_eq!(
            shell.video_frames.get(id).expect("frame").texture.id(),
            texture_id
        );

        shell.clear_video_frame(id);
        assert!(!shell.video_frames.contains_key(id));
        assert_eq!(shell.video_frame_pts_ms(id), None);
    }

    #[test]
    fn progress_scrub_previews_time_and_emits_a_seek_request() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        let id = "7697248772358769938";
        shell.set_playback_ui(Some(playback_snapshot(id, 0.0, 4.0, false)));
        frame(&context, &mut shell, 0.0, Vec::new());

        // With the expanded rail the stage is 10px inside the central panel:
        // x 250..1270, y 62..762; the scrub strip sits 12px above the 44px bar.
        let pos = egui::pos2(250.0 + (1270.0 - 250.0) * 0.5, 762.0 - 44.0 - 4.0);
        let held = frame_with_text(&context, &mut shell, 0.05, pointer(pos, true));
        assert!(held.contains("00:02 / 00:04"), "{held}");
        assert!(shell.take_seek_request().is_none());

        let released = frame_with_text(&context, &mut shell, 0.06, pointer(pos, false));
        assert!(released.contains("00:02 / 00:04"), "{released}");
        let seek = shell.take_seek_request().expect("seek request");
        assert!((seek - 2.0).abs() < 0.05, "seek target {seek}");
        assert!(shell.take_seek_request().is_none());

        // Without an engine snapshot, seek_to moves the mocked clock too.
        let mut mock = Shell::new(feed());
        assert!(mock.seek_to(2.0));
        assert_eq!(mock.play_position_s, 2.0);
        assert_eq!(mock.take_seek_request(), Some(2.0));
        assert!(!mock.seek_to(f64::NAN));
    }

    #[test]
    fn poster_fallback_buffering_audio_and_error_states_are_honest() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        let id = "7697248772358769938";
        let mut snapshot = playback_snapshot(id, 0.0, 3.066, true);
        snapshot.buffering = true;
        shell.set_playback_ui(Some(snapshot));
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Loading video"), "{text}");
        assert!(text.contains("00:00 / 00:03"), "{text}");
        assert!(shell.video_frames.is_empty());
        assert!(
            shell.art.contains_key(id),
            "the poster fallback stays resident until a frame arrives"
        );

        shell.muted = true;
        let text = frame_text(&context, &mut shell, 0.01);
        assert!(text.contains("Muted"), "{text}");
        assert_eq!(shell.volume, 1.0);
        assert_eq!(
            shell
                .playback_ui()
                .and_then(|snapshot| snapshot.audio.as_ref())
                .map(|audio| audio.codec.as_str()),
            Some("AAC-LC")
        );

        let mut errored = playback_snapshot(id, 0.0, 3.066, false);
        errored.error = Some("decoder error: bad NAL".to_owned());
        shell.set_playback_ui(Some(errored));
        let text = frame_text(&context, &mut shell, 0.02);
        assert!(
            text.contains("Media error: decoder error: bad NAL"),
            "{text}"
        );
        assert!(!text.contains("Loading video"), "{text}");
    }

    #[test]
    fn playback_source_chip_is_localized() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        let id = "7697248772358769938";

        for (source, expected) in [
            (PlaybackSourceUi::Streaming, "Streaming"),
            (PlaybackSourceUi::Cached, "Cached"),
            (PlaybackSourceUi::LocalFile, "Local file"),
        ] {
            let mut snapshot = playback_snapshot(id, 1.0, 3.0, true);
            snapshot.source = Some(source);
            shell.set_playback_ui(Some(snapshot));
            let text = frame_text(&context, &mut shell, 0.0);
            assert!(text.contains(expected), "{source:?}: {text}");
        }

        shell.set_language(Language::Vi);
        let mut snapshot = playback_snapshot(id, 1.0, 3.0, true);
        snapshot.source = Some(PlaybackSourceUi::LocalFile);
        shell.set_playback_ui(Some(snapshot.clone()));
        let text = frame_text(&context, &mut shell, 0.05);
        assert!(text.contains("Tệp cục bộ"), "{text}");
        assert!(!text.contains("Local fallback"), "{text}");
        snapshot.source = Some(PlaybackSourceUi::Cached);
        shell.set_playback_ui(Some(snapshot));
        let text = frame_text(&context, &mut shell, 0.1);
        assert!(text.contains("Đã lưu"), "{text}");

        // A loading frame carries the source alongside the loading hint.
        let mut snapshot = playback_snapshot(id, 0.0, 3.0, true);
        snapshot.buffering = true;
        snapshot.source = Some(PlaybackSourceUi::Streaming);
        shell.set_playback_ui(Some(snapshot));
        shell.set_language(Language::En);
        let text = frame_text(&context, &mut shell, 0.2);
        assert!(text.contains("Loading video · Streaming"), "{text}");
    }

    #[test]
    fn empty_feed_with_error_shows_connection_state_not_fixture_pipeline() {
        let context = egui::Context::default();
        for (language, title, hint) in [
            (Language::Vi, "Không tải được feed", "kiểm tra kết nối mạng"),
            (
                Language::En,
                "Could not load the feed",
                "Check your network connection",
            ),
        ] {
            let error = match language {
                Language::Vi => {
                    "Không có kết nối mạng: không tải được feed trực tuyến. Hãy kiểm tra kết nối rồi mở lại ứng dụng."
                }
                Language::En => {
                    "No network connection: the live feed could not be loaded. Check your connection and reopen the app."
                }
            };
            let mut shell = Shell::new(Vec::new());
            shell.set_language(language);
            shell.feed_error = Some(error.to_owned());
            let text = frame_text(&context, &mut shell, 0.0);
            assert!(text.contains(title), "{text}");
            assert!(text.contains(error), "{text}");
            assert!(text.contains(hint), "{text}");
            assert!(text.contains("--offline"), "{text}");
            assert!(!text.contains("Pipeline fixture"), "{text}");
            assert!(!text.contains("fixture pipeline"), "{text}");
        }
    }

    #[test]
    fn settings_shows_cache_usage_and_can_request_a_clear() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        shell.navigate(Route::Settings);
        shell.set_cache_status(Some(CacheStatusUi {
            entries: 2,
            bytes: 1_572_864,
            budget: 384 * 1024 * 1024,
        }));

        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Media cache"), "{text}");
        assert!(text.contains("2 items · 1.5 / 384 MiB"), "{text}");
        assert!(text.contains("Clear media cache"), "{text}");

        assert!(!shell.take_cache_clear_request());
        shell.request_cache_clear();
        assert!(shell.take_cache_clear_request());
        assert!(!shell.take_cache_clear_request());

        // A fresh context paints the whole settings page; a second frame on the
        // same context clips content below the scroll fold.
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        shell.navigate(Route::Settings);
        shell.set_cache_status(None);
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Media cache"), "{text}");
        assert!(text.contains("No on-disk media cache"), "{text}");
    }

    #[test]
    fn settled_paused_shell_requests_no_repaint_and_polls_only_background_work() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        let id = "7697248772358769938";
        let mut snapshot = playback_snapshot(id, 1.0, 3.0, false);
        shell.set_playback_ui(Some(snapshot.clone()));

        let delay = |shell: &mut Shell, context: &egui::Context, time: f64| {
            let raw = RawInput {
                screen_rect: Some(screen()),
                time: Some(time),
                focused: true,
                ..Default::default()
            };
            let mut output = context.run_ui(raw, |ui| shell.ui(ui));
            output.textures_delta.clear();
            output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|viewport| viewport.repaint_delay)
                .unwrap_or(Duration::MAX)
        };

        // Warm up any one-time layout/theme transitions.
        let _ = delay(&mut shell, &context, 0.0);
        let _ = delay(&mut shell, &context, 1.0);
        assert_eq!(
            delay(&mut shell, &context, 2.0),
            Duration::MAX,
            "a settled paused player must not wake the event loop"
        );

        snapshot.background_pending = true;
        shell.set_playback_ui(Some(snapshot.clone()));
        let pending = delay(&mut shell, &context, 2.05);
        assert!(
            pending > Duration::ZERO && pending <= BACKGROUND_POLL,
            "{pending:?}"
        );

        snapshot.background_pending = false;
        snapshot.preview_pending = true;
        shell.set_playback_ui(Some(snapshot.clone()));
        assert_eq!(delay(&mut shell, &context, 2.1), Duration::ZERO);

        snapshot.preview_pending = false;
        snapshot.playing = true;
        shell.set_playback_ui(Some(snapshot.clone()));
        assert_eq!(delay(&mut shell, &context, 2.15), Duration::ZERO);

        // Without an installed engine the fixture clock also rests when paused.
        let mut fixture = Shell::new(feed());
        fixture.playing = false;
        let _ = delay(&mut fixture, &context, 3.0);
        let _ = delay(&mut fixture, &context, 4.0);
        assert_eq!(delay(&mut fixture, &context, 5.0), Duration::MAX);
        fixture.playing = true;
        assert_eq!(delay(&mut fixture, &context, 5.1), Duration::ZERO);
    }

    #[test]
    fn feed_scrolling_prunes_decoded_art_posters_and_textures_to_the_active_window() {
        let context = egui::Context::default();
        let mut cards = Vec::new();
        for index in 0..5 {
            cards.push(card(&format!("item-{index}"), &format!("user{index}")));
        }
        let mut shell = Shell::new(cards);
        shell.playing = false;
        for index in 0..5 {
            let id = format!("item-{index}");
            assert!(shell.set_card_poster(&id, 2, 2, vec![index as u8; 16]));
        }
        assert!(shell.set_card_video_frame("item-0", 2, 2, vec![7; 16], 0));
        frame(&context, &mut shell, 0.0, Vec::new());
        assert!(shell.art.contains_key("item-0"));
        assert!(shell.art.contains_key("item-1"));
        assert!(!shell.art.contains_key("item-4"));
        assert!(shell.video_frames.contains_key("item-0"));
        let kept: HashSet<&str> = shell.posters.keys().map(String::as_str).collect();
        assert_eq!(kept, HashSet::from(["item-0", "item-1"]));

        shell.pager.jump_to(2);
        for index in 0..5 {
            let id = format!("item-{index}");
            assert!(shell.set_card_poster(&id, 2, 2, vec![index as u8; 16]));
        }
        assert!(shell.set_card_video_frame("item-2", 2, 2, vec![9; 16], 0));
        frame(&context, &mut shell, 0.1, Vec::new());
        let kept: HashSet<&str> = shell.posters.keys().map(String::as_str).collect();
        assert_eq!(kept, HashSet::from(["item-1", "item-2", "item-3"]));
        assert!(shell.video_frames.contains_key("item-2"));
        assert!(!shell.video_frames.contains_key("item-0"));

        shell.pager.jump_to(4);
        frame(&context, &mut shell, 0.2, Vec::new());
        let kept: HashSet<&str> = shell.posters.keys().map(String::as_str).collect();
        assert_eq!(kept, HashSet::from(["item-3"]));
        let kept_art: HashSet<&str> = shell.art.keys().map(String::as_str).collect();
        assert_eq!(kept_art, HashSet::from(["item-3", "item-4"]));
        assert!(!shell.video_frames.contains_key("item-2"));
        assert!(shell.video_pending.is_empty());
    }

    #[test]
    fn ended_external_playback_advances_only_when_auto_advance_is_on() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        let id = "7697248772358769938";
        let mut snapshot = playback_snapshot(id, 3.066, 3.066, false);
        snapshot.ended = true;
        shell.set_playback_ui(Some(snapshot));
        shell.auto_advance = false;
        frame(&context, &mut shell, 0.0, Vec::new());
        assert_eq!(shell.pager.target(), 0);
        assert!(!shell.playing);

        shell.auto_advance = true;
        frame(&context, &mut shell, 0.1, Vec::new());
        assert_eq!(shell.pager.target(), 1);
    }

    #[test]
    fn set_feed_clears_video_textures_playback_state_and_pending_seek() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        let id = "7697248772358769938";
        shell.set_playback_ui(Some(playback_snapshot(id, 1.0, 3.0, true)));
        assert!(shell.set_card_video_frame(id, 4, 4, vec![1; 64], 1000));
        shell.seek_to(0.5);
        frame(&context, &mut shell, 0.0, Vec::new());
        assert!(shell.video_frames.contains_key(id));

        shell.set_feed(feed());
        assert!(shell.video_frames.is_empty());
        assert!(shell.video_pending.is_empty());
        assert!(shell.playback_ui().is_none());
        assert_eq!(shell.take_seek_request(), None);
        assert!(shell.scrub.is_none());
        assert_eq!(shell.play_position_s, 0.0);
    }

    #[test]
    fn profile_and_suggestions_render_real_public_data() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_profile(ProfileView {
            handle: "tiktok".to_owned(),
            user_id: "107955".to_owned(),
            sec_uid: "MS4wLjABAAAAfixture".to_owned(),
            nickname: "TikTok".to_owned(),
            verified: true,
            signature: "Your next discovery is waiting on TikTok.".to_owned(),
            followers: 97_886_491,
            following: 2,
            likes: 472_410_748,
            videos: 1_526,
        });
        shell.navigate(Route::Profile("tiktok".to_owned()));
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(
            text.contains("Your next discovery is waiting on TikTok."),
            "{text}"
        );
        assert!(text.contains("Đã xác minh"), "{text}");

        shell.set_suggestions(vec![SuggestionView {
            word: "trending fixture word".to_owned(),
            group_id: Some("123".to_owned()),
        }]);
        shell.navigate(Route::Search(String::new()));
        let text = frame_text(&context, &mut shell, 0.1);
        assert!(text.contains("trending fixture word"), "{text}");
        assert!(text.contains("Thịnh hành"), "{text}");

        shell.set_suggestions(Vec::new());
        shell.set_suggestions_error("Gợi ý bị chặn bởi WAF");
        let text = frame_text(&context, &mut shell, 0.2);
        assert!(text.contains("Gợi ý bị chặn bởi WAF"), "{text}");
    }

    #[test]
    fn following_view_requires_login_then_renders_the_authenticated_feed() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.navigate(Route::Following);
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Đăng nhập để xem Following"), "{text}");
        assert!(!shell.take_following_request());

        shell.set_signed_in(true);
        let _ = frame_text(&context, &mut shell, 0.1);
        assert!(shell.take_following_request());
        assert!(shell.following_loading);
        let _ = frame_text(&context, &mut shell, 0.2);

        let mut following_card = card("following-1", "bob");
        following_card.caption = "following caption".to_owned();
        shell.set_following_feed(vec![following_card.clone()], false);
        let text = frame_text(&context, &mut shell, 0.3);
        assert!(text.contains("following caption"), "{text}");
        assert!(text.contains("Đã tải hết video Following."), "{text}");
        assert_eq!(shell.following_feed().len(), 1);

        // Appending deduplicates against the visible list and reports fresh ids.
        let mut second = card("following-2", "carol");
        second.caption = "second following".to_owned();
        assert_eq!(
            shell.append_following_feed(vec![following_card, second], true),
            1
        );
        assert_eq!(shell.following_feed().len(), 2);
        let text = frame_text(&context, &mut shell, 0.4);
        assert!(text.contains("Tải thêm"), "{text}");

        shell.fail_following("WAF challenge");
        let text = frame_text(&context, &mut shell, 0.5);
        assert!(text.contains("WAF challenge"), "{text}");
        assert_eq!(shell.following_feed().len(), 2);
    }

    #[test]
    fn profile_follow_and_videos_use_the_signed_in_session() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_signed_in(true);
        shell.set_profile(ProfileView {
            handle: "alice".to_owned(),
            user_id: "user-1".to_owned(),
            sec_uid: "sec-1".to_owned(),
            nickname: "Alice".to_owned(),
            verified: false,
            signature: "hello".to_owned(),
            followers: 10,
            following: 2,
            likes: 30,
            videos: 4,
        });
        shell.navigate(Route::Profile("alice".to_owned()));
        let _ = frame_text(&context, &mut shell, 0.0);
        assert_eq!(
            shell.take_profile_videos_request(),
            Some(("alice".to_owned(), "sec-1".to_owned()))
        );
        assert!(shell.take_profile_videos_request().is_none());

        let mut video = card("profile-video-1", "alice");
        video.caption = "profile video caption".to_owned();
        shell.set_profile_videos("alice", vec![video]);
        let text = frame_text(&context, &mut shell, 0.1);
        assert!(text.contains("profile video caption"), "{text}");
        assert_eq!(shell.profile_videos().len(), 1);

        shell.toggle_follow_profile("alice");
        assert_eq!(
            shell.take_social_intents(),
            vec![SocialIntent::Follow {
                user_id: "user-1".to_owned(),
                sec_uid: "sec-1".to_owned(),
                follow: true,
            }]
        );
        let text = frame_text(&context, &mut shell, 0.2);
        assert!(text.contains("Đang theo dõi"), "{text}");

        shell.toggle_follow_profile("alice");
        assert_eq!(
            shell.take_social_intents(),
            vec![SocialIntent::Follow {
                user_id: "user-1".to_owned(),
                sec_uid: "sec-1".to_owned(),
                follow: false,
            }]
        );
        shell.fail_profile_videos("alice", "profile grid failed");
        let text = frame_text(&context, &mut shell, 0.3);
        assert!(text.contains("profile grid failed"), "{text}");
    }

    #[test]
    fn like_and_bookmark_queue_server_intents_when_signed_in_only() {
        let mut shell = Shell::new(feed());
        let target = feed()[0].clone();
        shell.set_liked_on(target.clone(), true);
        assert!(shell.take_social_intents().is_empty());
        assert!(matches!(
            shell.take_library_intents().as_slice(),
            [LibraryIntent::SetLiked { liked: true, .. }]
        ));

        shell.set_signed_in(true);
        shell.set_liked_on(target.clone(), false);
        assert_eq!(
            shell.take_social_intents(),
            vec![SocialIntent::Like {
                aweme_id: target.id.clone(),
                liked: false,
            }]
        );
        assert!(matches!(
            shell.take_library_intents().as_slice(),
            [LibraryIntent::SetLiked { liked: false, .. }]
        ));

        shell.set_bookmarked_on(target.clone(), true);
        assert_eq!(
            shell.take_social_intents(),
            vec![SocialIntent::Bookmark {
                aweme_id: target.id.clone(),
                bookmarked: true,
            }]
        );
        assert!(matches!(
            shell.take_library_intents().as_slice(),
            [LibraryIntent::SetBookmarked {
                bookmarked: true,
                ..
            }]
        ));

        shell.set_signed_in(false);
        shell.set_bookmarked_on(target.clone(), false);
        assert!(shell.take_social_intents().is_empty());
        assert!(matches!(
            shell.take_library_intents().as_slice(),
            [LibraryIntent::SetBookmarked {
                bookmarked: false,
                ..
            }]
        ));
    }

    #[test]
    fn comment_composer_publishes_only_when_signed_in() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.comments_open = true;
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Đăng nhập để bình luận"), "{text}");
        shell.comment_draft = "draft while signed out".to_owned();
        shell.submit_comment("item-1");
        assert!(shell.take_social_intents().is_empty());
        assert!(shell.take_login_request());
        assert_eq!(shell.comment_draft, "draft while signed out");

        shell.set_signed_in(true);
        shell.comment_draft = "  signed in comment  ".to_owned();
        let _ = frame_text(&context, &mut shell, 0.1);
        shell.submit_comment("item-1");
        assert_eq!(
            shell.take_social_intents(),
            vec![SocialIntent::CommentPublish {
                aweme_id: "item-1".to_owned(),
                text: "signed in comment".to_owned(),
            }]
        );
        assert!(shell.comment_draft.is_empty());
        assert!(
            shell
                .status_message
                .as_deref()
                .is_some_and(|message| message.contains("Đang gửi bình luận"))
        );
    }

    #[test]
    fn upload_view_queues_picker_and_upload_intents() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.navigate(Route::Upload);
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Đăng nhập để đăng video"), "{text}");
        shell.pick_upload_file();
        assert_eq!(shell.take_upload_intents(), vec![UploadIntent::PickFile]);

        shell.set_signed_in(true);
        let text = frame_text(&context, &mut shell, 0.1);
        assert!(text.contains("Chọn tệp MP4"), "{text}");
        shell.set_upload_path("C:\\clips\\demo.mp4");
        shell.upload_caption = "  my caption  ".to_owned();
        shell.submit_upload();
        assert_eq!(
            shell.take_upload_intents(),
            vec![UploadIntent::Upload {
                path: "C:\\clips\\demo.mp4".to_owned(),
                caption: "my caption".to_owned(),
            }]
        );

        shell.set_upload_busy(true);
        shell.submit_upload();
        assert!(shell.take_upload_intents().is_empty());
        shell.set_upload_status("Uploaded project 42");
        assert!(!shell.upload_busy);
        assert_eq!(shell.upload_status.as_deref(), Some("Uploaded project 42"));
        shell.set_upload_error("network down");
        assert_eq!(shell.upload_error.as_deref(), Some("network down"));
        let text = frame_text(&context, &mut shell, 0.2);
        assert!(text.contains("network down"), "{text}");
    }

    #[test]
    fn signing_out_clears_signed_in_views_and_pending_intents() {
        let mut shell = Shell::new(feed());
        shell.set_signed_in(true);
        shell.set_following_feed(vec![card("f-1", "bob")], true);
        shell.set_profile_videos("alice", vec![card("p-1", "alice")]);
        shell.set_upload_path("clip.mp4");
        shell.upload_caption = "caption".to_owned();
        shell.comment_draft = "draft".to_owned();
        shell.set_liked_on(feed()[0].clone(), true);
        let _ = shell.take_social_intents();
        let _ = shell.take_upload_intents();

        shell.set_signed_in(false);
        assert!(!shell.is_signed_in());
        assert!(shell.following_feed().is_empty());
        assert!(shell.profile_videos().is_empty());
        assert!(shell.upload_path.is_none());
        assert!(shell.upload_caption.is_empty());
        assert!(shell.comment_draft.is_empty());
        assert!(shell.take_social_intents().is_empty());
        assert!(!shell.take_following_request());
    }

    fn library_view(
        card: FeedCard,
        liked: bool,
        bookmarked: bool,
        saved_at: Option<u64>,
        last_viewed_at: Option<u64>,
        view_count: u64,
    ) -> LibraryItemView {
        LibraryItemView {
            card,
            liked,
            bookmarked,
            saved_at,
            last_viewed_at,
            cached_at: None,
            view_count,
        }
    }

    #[test]
    fn format_epoch_date_uses_utc_calendar_dates() {
        assert_eq!(format_epoch_date(0), "01/01/1970");
        assert_eq!(format_epoch_date(1_700_000_000), "14/11/2023");
        assert_eq!(format_epoch_date(1_792_155_392), "16/10/2026");
    }

    #[test]
    fn player_shortcuts_drive_playback_seek_audio_and_local_flags() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        let id = "7697248772358769938";
        shell.set_reduced_motion(true);
        shell.set_playback_ui(Some(playback_snapshot(id, 4.0, 6.0, true)));
        frame(&context, &mut shell, 0.0, Vec::new());
        let _ = shell.take_library_intents();

        frame(
            &context,
            &mut shell,
            0.1,
            vec![press(Key::Space, Modifiers::NONE)],
        );
        assert!(!shell.playing);
        assert_eq!(
            shell.playback_ui().map(|snapshot| snapshot.playing),
            Some(false)
        );

        frame(
            &context,
            &mut shell,
            0.2,
            vec![press(Key::ArrowRight, Modifiers::NONE)],
        );
        assert_eq!(
            shell.playback_ui().map(|snapshot| snapshot.position_s),
            Some(6.0)
        );
        assert_eq!(shell.take_seek_request(), Some(6.0));

        frame(
            &context,
            &mut shell,
            0.3,
            vec![press(Key::ArrowLeft, Modifiers::NONE)],
        );
        assert_eq!(
            shell.playback_ui().map(|snapshot| snapshot.position_s),
            Some(1.0)
        );
        assert_eq!(shell.take_seek_request(), Some(1.0));

        frame(
            &context,
            &mut shell,
            0.4,
            vec![press(Key::M, Modifiers::NONE)],
        );
        assert!(shell.muted);

        frame(
            &context,
            &mut shell,
            0.5,
            vec![press(Key::L, Modifiers::NONE)],
        );
        assert!(shell.liked.contains(id));
        assert_eq!(
            shell.take_library_intents(),
            vec![LibraryIntent::SetLiked {
                card: feed()[0].clone(),
                liked: true,
            }]
        );

        frame(
            &context,
            &mut shell,
            0.6,
            vec![press(Key::C, Modifiers::NONE)],
        );
        assert!(shell.comments_open);
        frame(
            &context,
            &mut shell,
            0.7,
            vec![press(Key::H, Modifiers::NONE)],
        );
        assert!(shell.hide_captions);
        frame(
            &context,
            &mut shell,
            0.8,
            vec![press(Key::F, Modifiers::NONE)],
        );
        assert!(shell.fullscreen);

        // Modified letter keys do not trigger the plain player shortcuts.
        frame(
            &context,
            &mut shell,
            0.9,
            vec![press(Key::M, Modifiers::CTRL)],
        );
        assert!(shell.muted);

        frame(
            &context,
            &mut shell,
            1.0,
            vec![press(Key::ArrowDown, Modifiers::NONE)],
        );
        assert_eq!(shell.pager.target(), 1);
        let intents = shell.take_library_intents();
        assert!(
            intents.iter().any(|intent| matches!(
                intent,
                LibraryIntent::Viewed(card) if card.id == "7693113599358864647"
            )),
            "{intents:?}"
        );
        frame(
            &context,
            &mut shell,
            1.2,
            vec![press(Key::ArrowUp, Modifiers::NONE)],
        );
        assert_eq!(shell.pager.target(), 0);

        // Seeking without an engine snapshot moves the fixture clock too.
        let mut fixture = Shell::new(feed());
        assert!(fixture.seek_to(2.0));
        assert_eq!(fixture.take_seek_request(), Some(2.0));
        assert!(fixture.seek_by(5.0));
        assert_eq!(fixture.play_position_s, 6.0);
        assert_eq!(fixture.take_seek_request(), Some(6.0));
        assert!(!fixture.seek_by(f64::NAN));
    }

    #[test]
    fn shortcuts_are_suppressed_while_typing_in_search() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        frame(&context, &mut shell, 0.0, Vec::new());
        let _ = shell.take_library_intents();
        let search_id = egui::Id::unique("shell-search");
        context.memory_mut(|memory| memory.request_focus(search_id));
        frame(&context, &mut shell, 0.1, Vec::new());
        assert_eq!(context.memory(|memory| memory.focused()), Some(search_id));

        let playing = shell.playing;
        frame(
            &context,
            &mut shell,
            0.2,
            vec![
                press(Key::Space, Modifiers::NONE),
                press(Key::M, Modifiers::NONE),
                press(Key::L, Modifiers::NONE),
                press(Key::Questionmark, Modifiers::NONE),
            ],
        );
        assert_eq!(shell.playing, playing);
        assert!(!shell.muted);
        assert!(shell.liked.is_empty());
        assert!(!shell.shortcuts_open);
    }

    #[test]
    fn question_mark_opens_localized_help_and_blocks_other_shortcuts() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_reduced_motion(true);
        frame(&context, &mut shell, 0.0, Vec::new());
        let _ = shell.take_library_intents();

        frame(
            &context,
            &mut shell,
            0.1,
            vec![press(Key::Questionmark, Modifiers::NONE)],
        );
        assert!(shell.shortcuts_open);
        let text = frame_text(&context, &mut shell, 0.2);
        assert!(text.contains("Phím tắt"), "{text}");
        assert!(text.contains("Phát / tạm dừng"), "{text}");

        let playing = shell.playing;
        frame(
            &context,
            &mut shell,
            0.3,
            vec![
                press(Key::Space, Modifiers::NONE),
                press(Key::M, Modifiers::NONE),
                press(Key::J, Modifiers::NONE),
            ],
        );
        assert_eq!(shell.playing, playing);
        assert!(!shell.muted);
        assert_eq!(shell.pager.target(), 0);
        assert!(shell.shortcuts_open);

        frame(
            &context,
            &mut shell,
            0.4,
            vec![press(Key::Escape, Modifiers::NONE)],
        );
        assert!(!shell.shortcuts_open);

        frame(
            &context,
            &mut shell,
            0.5,
            vec![press(Key::Slash, Modifiers::SHIFT)],
        );
        assert!(shell.shortcuts_open);
        shell.set_language(Language::En);
        let text = frame_text(&context, &mut shell, 0.6);
        assert!(text.contains("Keyboard shortcuts"), "{text}");
        assert!(text.contains("Play / pause"), "{text}");
        frame(
            &context,
            &mut shell,
            0.7,
            vec![press(Key::Questionmark, Modifiers::NONE)],
        );
        assert!(!shell.shortcuts_open);
    }

    #[test]
    fn escape_closes_overlay_then_comments_and_status() {
        let mut shell = Shell::new(feed());
        shell.comments_open = true;
        shell.status_message = Some("status text".to_owned());
        shell.shortcuts_open = true;
        let context = egui::Context::default();
        frame(
            &context,
            &mut shell,
            0.0,
            vec![press(Key::Escape, Modifiers::NONE)],
        );
        assert!(!shell.shortcuts_open);
        assert!(shell.comments_open);
        assert_eq!(shell.status_message.as_deref(), Some("status text"));
        frame(
            &context,
            &mut shell,
            0.1,
            vec![press(Key::Escape, Modifiers::NONE)],
        );
        assert!(!shell.comments_open);
        assert!(shell.status_message.is_none());
    }

    #[test]
    fn player_shortcuts_only_fire_on_the_feed_and_help_is_global() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_reduced_motion(true);
        frame(&context, &mut shell, 0.0, Vec::new());
        let _ = shell.take_library_intents();
        shell.navigate(Route::Settings);
        frame(
            &context,
            &mut shell,
            0.1,
            vec![
                press(Key::Space, Modifiers::NONE),
                press(Key::M, Modifiers::NONE),
                press(Key::L, Modifiers::NONE),
                press(Key::C, Modifiers::NONE),
                press(Key::H, Modifiers::NONE),
                press(Key::J, Modifiers::NONE),
            ],
        );
        assert_eq!(shell.route, Route::Settings);
        assert!(shell.playing);
        assert!(!shell.muted);
        assert!(shell.liked.is_empty());
        assert!(!shell.comments_open);
        assert!(!shell.hide_captions);
        assert_eq!(shell.pager.target(), 0);

        frame(
            &context,
            &mut shell,
            0.2,
            vec![press(Key::Questionmark, Modifiers::NONE)],
        );
        assert!(shell.shortcuts_open);
    }

    #[test]
    fn saved_and_history_views_render_local_library_and_emit_intents() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        let cards = feed();
        let saved_card = cards[0].clone();
        let liked_card = cards[1].clone();
        let saved = library_view(
            saved_card.clone(),
            false,
            true,
            Some(1_700_000_000),
            None,
            2,
        );
        let liked = library_view(
            liked_card.clone(),
            true,
            false,
            Some(1_700_000_100),
            Some(1_700_000_200),
            3,
        );
        let history = library_view(
            saved_card.clone(),
            true,
            true,
            Some(1_700_000_000),
            Some(1_700_000_300),
            4,
        );
        shell.set_library(vec![saved], vec![liked], vec![history]);
        assert!(shell.liked.contains(&liked_card.id));
        assert!(shell.bookmarked.contains(&saved_card.id));
        assert!(shell.liked.contains(&saved_card.id));

        shell.navigate(Route::Saved);
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Đã lưu / Lịch sử"), "{text}");
        assert!(text.contains("Đã lưu (1)"), "{text}");
        assert!(text.contains("Đã thích (1)"), "{text}");
        assert!(text.contains("Lịch sử xem (1)"), "{text}");
        assert!(text.contains("@alice"), "{text}");
        assert!(text.contains("@bob"), "{text}");
        assert!(text.contains("lượt xem"), "{text}");
        assert!(text.contains("14/11/2023"), "{text}");
        assert!(text.contains("Bỏ lưu"), "{text}");
        assert!(text.contains("Bỏ thích"), "{text}");
        assert!(text.contains("Xóa lịch sử"), "{text}");

        shell.set_bookmarked_on(saved_card.clone(), false);
        assert!(shell.library_saved.is_empty());
        assert!(!shell.bookmarked.contains(&saved_card.id));
        assert_eq!(
            shell.take_library_intents(),
            vec![LibraryIntent::SetBookmarked {
                card: saved_card.clone(),
                bookmarked: false,
            }]
        );

        shell.clear_local_history();
        assert!(shell.library_history.is_empty());
        assert_eq!(
            shell.take_library_intents(),
            vec![LibraryIntent::ClearHistory]
        );
        assert!(
            shell
                .status_message
                .as_deref()
                .unwrap_or_default()
                .contains("Đã xóa lịch sử")
        );

        shell.set_liked_on(liked_card.clone(), false);
        assert!(shell.library_liked.is_empty());
        assert!(!shell.liked.contains(&liked_card.id));
        assert_eq!(
            shell.take_library_intents(),
            vec![LibraryIntent::SetLiked {
                card: liked_card,
                liked: false,
            }]
        );
    }

    #[test]
    fn local_search_results_render_alongside_trending_suggestions() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        shell.set_suggestions(vec![SuggestionView {
            word: "trending fixture word".to_owned(),
            group_id: None,
        }]);
        let item = library_view(
            shell.feed[0].clone(),
            false,
            true,
            Some(1_700_000_000),
            None,
            1,
        );
        shell.set_local_search_results("meo", vec![item]);
        shell.navigate(Route::Search("meo".to_owned()));
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("In your local library"), "{text}");
        assert!(text.contains("a fixture caption"), "{text}");
        assert!(text.contains("saved"), "{text}");
        assert!(text.contains("14/11/2023"), "{text}");
        assert!(text.contains("trending fixture word"), "{text}");

        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        let item = library_view(
            shell.feed[0].clone(),
            false,
            true,
            Some(1_700_000_000),
            None,
            1,
        );
        shell.set_local_search_results("meo", vec![item]);
        shell.navigate(Route::Search("dog".to_owned()));
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(
            text.contains("No local library items match this query."),
            "{text}"
        );
        assert!(!text.contains("a fixture caption"), "{text}");
    }

    #[test]
    fn signed_search_shows_sign_in_state_without_requesting() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        shell.navigate(Route::Search("cat".to_owned()));
        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("Search results"), "{text}");
        assert!(
            text.contains("TikTok requires a signed-in session for signed search"),
            "{text}"
        );
        assert!(text.contains("Sign in to search"), "{text}");
        assert!(shell.take_search_request().is_none());
    }

    #[test]
    fn signed_search_requests_once_renders_results_and_retries_errors() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        shell.set_signed_in(true);
        shell.navigate(Route::Search("  cat  ".to_owned()));

        let text = frame_text(&context, &mut shell, 0.0);
        assert!(text.contains("On TikTok"), "{text}");
        assert!(text.contains("Searching TikTok..."), "{text}");
        assert_eq!(shell.take_search_request().as_deref(), Some("cat"));
        assert!(shell.take_search_request().is_none());

        // While in flight the query is not requested a second time.
        let text = frame_text(&context, &mut shell, 0.02);
        assert!(text.contains("Searching TikTok..."), "{text}");
        assert!(shell.take_search_request().is_none());

        shell.set_search_results(
            "cat",
            vec![card("search-1", "search_author")],
            vec![SearchUserView {
                user_id: "u-1".to_owned(),
                unique_id: "bob".to_owned(),
                nickname: "Bob".to_owned(),
                signature: "bio".to_owned(),
                verified: true,
                sec_uid: None,
            }],
        );
        let text = frame_text(&context, &mut shell, 0.04);
        assert!(text.contains("@search_author"), "{text}");
        assert!(text.contains("Bob @bob"), "{text}");
        assert!(text.contains("Verified"), "{text}");
        assert!(shell.take_search_request().is_none());

        // A new query replaces the previous results and queues a fresh request.
        shell.navigate(Route::Search("dog".to_owned()));
        let text = frame_text(&context, &mut shell, 0.06);
        assert!(text.contains("Searching TikTok..."), "{text}");
        assert!(!text.contains("Bob @bob"), "{text}");
        assert_eq!(shell.take_search_request().as_deref(), Some("dog"));

        shell.fail_search("dog", "TikTok rate limited search");
        let text = frame_text(&context, &mut shell, 0.08);
        assert!(
            text.contains("Search results could not be loaded"),
            "{text}"
        );
        assert!(text.contains("TikTok rate limited search"), "{text}");
        assert!(text.contains("Retry"), "{text}");
        assert!(shell.take_search_request().is_none());

        shell.retry_search("dog");
        let text = frame_text(&context, &mut shell, 0.10);
        assert!(text.contains("Searching TikTok..."), "{text}");
        assert_eq!(shell.take_search_request().as_deref(), Some("dog"));

        shell.set_search_results("dog", Vec::new(), Vec::new());
        let text = frame_text(&context, &mut shell, 0.12);
        assert!(text.contains("No results"), "{text}");
        assert!(
            text.contains("TikTok returned no videos or accounts for this query."),
            "{text}"
        );
    }

    #[test]
    fn reset_search_and_comments_clears_session_state() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        shell.set_signed_in(true);
        shell.navigate(Route::Search("cat".to_owned()));
        let _ = frame_text(&context, &mut shell, 0.0);
        assert_eq!(shell.take_search_request().as_deref(), Some("cat"));
        shell.reset_search();
        let text = frame_text(&context, &mut shell, 0.02);
        assert!(text.contains("Searching TikTok..."), "{text}");
        assert_eq!(shell.take_search_request().as_deref(), Some("cat"));

        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        shell.comments_open = true;
        let _ = frame_text(&context, &mut shell, 0.04);
        assert_eq!(
            shell.take_comment_request().as_deref(),
            Some("7697248772358769938")
        );
        shell.reset_comments();
        let text = frame_text(&context, &mut shell, 0.06);
        assert!(text.contains("Loading comments..."), "{text}");
        assert_eq!(
            shell.take_comment_request().as_deref(),
            Some("7697248772358769938")
        );
    }

    #[test]
    fn feed_more_prefetches_at_halfway_of_a_twelve_item_feed() {
        let context = egui::Context::default();
        let cards: Vec<FeedCard> = (0..12)
            .map(|index| card(&format!("video-{index}"), &format!("author-{index}")))
            .collect();
        let mut shell = Shell::new(cards);
        shell.set_language(Language::En);
        let _ = frame_text(&context, &mut shell, 0.0);
        assert!(!shell.take_feed_more_request());

        // 5th video (index 4): still before halfway, no request.
        shell.pager.jump_to(4);
        let _ = frame_text(&context, &mut shell, 0.02);
        assert!(!shell.take_feed_more_request());

        // 6th video (index 5): halfway point raises the prefetch request.
        shell.pager.jump_to(5);
        let _ = frame_text(&context, &mut shell, 0.04);
        assert!(shell.take_feed_more_request());
    }

    #[test]
    fn feed_more_triggers_once_at_last_item_and_renders_status() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        let _ = frame_text(&context, &mut shell, 0.0);
        assert!(!shell.take_feed_more_request());

        shell.pager.jump_to(1);
        let text = frame_text(&context, &mut shell, 0.02);
        assert!(shell.take_feed_more_request());
        assert!(!text.contains("Loading more videos"), "{text}");

        // Once the binary marks the request in flight, no duplicate is raised
        // and the pending chip is painted.
        shell.set_feed_loading_more(true);
        let text = frame_text(&context, &mut shell, 0.04);
        assert!(!shell.take_feed_more_request());
        assert!(text.contains("Loading more videos"), "{text}");

        // Exhaustion shows the localized default status and stops triggering.
        shell.finish_feed_more(false, None);
        let text = frame_text(&context, &mut shell, 0.06);
        assert!(!shell.take_feed_more_request());
        assert!(text.contains("No more new videos to load"), "{text}");

        // A failure is honest and suppresses retries while on the last card.
        shell.fail_feed_more("Blocked by WAF challenge");
        let text = frame_text(&context, &mut shell, 0.08);
        assert!(!shell.take_feed_more_request());
        assert!(text.contains("Could not load more"), "{text}");
        assert!(text.contains("Blocked by WAF challenge"), "{text}");

        // Moving back before the threshold clears the error and re-arms prefetch.
        shell.pager.jump_to(0);
        let _ = frame_text(&context, &mut shell, 0.10);
        assert!(shell.feed_more_error.is_none());
        shell.pager.jump_to(1);
        let _ = frame_text(&context, &mut shell, 0.12);
        assert!(shell.take_feed_more_request());
    }

    #[test]
    fn append_feed_dedupes_and_extends_pager() {
        let mut shell = Shell::new(feed());
        let added = shell.append_feed(vec![
            card("7693113599358864647", "duplicate"),
            card("fresh-id", "carol"),
            card("fresh-id", "carol-again"),
        ]);
        assert_eq!(added, 1);
        assert_eq!(shell.feed.len(), 3);
        assert_eq!(shell.pager.max_index(), 2);
        assert_eq!(shell.feed[2].author_handle, "carol");

        shell.finish_feed_more(false, None);
        let added = shell.append_feed(vec![card("second-fresh", "dave")]);
        assert_eq!(added, 1);
        assert_eq!(shell.feed.len(), 4);
        assert_eq!(shell.pager.max_index(), 3);
        assert!(!shell.feed_more_exhausted);
    }

    #[test]
    fn audio_tooltip_reports_sink_state_and_device_error() {
        let id = "7697248772358769938";
        let mut snapshot = playback_snapshot(id, 0.0, 3.0, true);
        snapshot.audio.as_mut().expect("audio").output = "device".to_owned();
        let note = audio_tooltip(Language::En, &snapshot);
        assert!(note.contains("device speaker"), "{note}");
        assert!(!note.contains("device error"), "{note}");

        snapshot.audio.as_mut().expect("audio").output = "silent".to_owned();
        let note = audio_tooltip(Language::Vi, &snapshot);
        assert!(note.contains("im lặng (null sink)"), "{note}");

        {
            let audio = snapshot.audio.as_mut().expect("audio");
            audio.output = "silent (device unavailable)".to_owned();
            audio.error = Some("no output device".to_owned());
        }
        let note = audio_tooltip(Language::En, &snapshot);
        assert!(note.contains("silent (device unavailable)"), "{note}");
        assert!(note.contains("device error: no output device"), "{note}");

        {
            let audio = snapshot.audio.as_mut().expect("audio");
            audio.output = "off".to_owned();
            audio.error = None;
        }
        let note = audio_tooltip(Language::Vi, &snapshot);
        assert!(note.contains("tắt"), "{note}");
    }

    #[test]
    fn viewed_intent_is_emitted_once_per_active_item_and_set_feed_keeps_flags() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_reduced_motion(true);
        frame(&context, &mut shell, 0.0, Vec::new());
        assert_eq!(
            shell.take_library_intents(),
            vec![LibraryIntent::Viewed(feed()[0].clone())]
        );
        frame(&context, &mut shell, 0.1, Vec::new());
        assert!(shell.take_library_intents().is_empty());

        frame(
            &context,
            &mut shell,
            0.2,
            vec![press(Key::J, Modifiers::NONE)],
        );
        assert_eq!(
            shell.take_library_intents(),
            vec![LibraryIntent::Viewed(feed()[1].clone())]
        );

        shell.liked.insert(feed()[0].id.clone());
        shell.bookmarked.insert(feed()[1].id.clone());
        shell.set_feed(feed());
        assert!(shell.liked.contains(&feed()[0].id));
        assert!(shell.bookmarked.contains(&feed()[1].id));

        shell.navigate(Route::Item(feed()[1].id.clone()));
        assert_eq!(shell.route, Route::Item(feed()[1].id.clone()));
        shell.navigate(Route::ForYou);
        frame(&context, &mut shell, 0.3, Vec::new());
        let intents = shell.take_library_intents();
        assert!(
            intents.iter().any(|intent| matches!(
                intent,
                LibraryIntent::Viewed(card) if card.id == "7697248772358769938"
            )),
            "{intents:?}"
        );
    }

    fn frame_output(
        context: &egui::Context,
        shell: &mut Shell,
        time: f64,
        mut events: Vec<Event>,
        viewport: (Option<bool>, Option<bool>),
    ) -> egui::FullOutput {
        if !events.is_empty() {
            let modifiers = event_modifiers(&events);
            events.insert(0, Event::ModifiersChanged(modifiers));
        }
        let mut raw = RawInput {
            screen_rect: Some(screen()),
            time: Some(time),
            focused: true,
            events,
            ..Default::default()
        };
        if let Some(info) = raw.viewports.get_mut(&egui::ViewportId::ROOT) {
            info.maximized = viewport.0;
            info.fullscreen = viewport.1;
        }
        let mut output = context.run_ui(raw, |ui| shell.ui(ui));
        output.textures_delta.clear();
        output
    }

    fn viewport_commands(output: &egui::FullOutput) -> &[ViewportCommand] {
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.commands.as_slice())
            .unwrap_or(&[])
    }

    fn window_commands(output: &egui::FullOutput) -> Vec<&ViewportCommand> {
        viewport_commands(output)
            .iter()
            .filter(|command| !matches!(command, ViewportCommand::SetTheme(_)))
            .collect()
    }

    fn shape_text_of(output: &egui::FullOutput) -> String {
        let mut text = String::new();
        for clipped in &output.shapes {
            shape_text(&clipped.shape, &mut text);
        }
        text
    }

    fn collect_spinner_shapes(
        shape: &egui::Shape,
        circles: &mut Vec<egui::Pos2>,
        paths: &mut Vec<(Vec<egui::Pos2>, f32, bool)>,
    ) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_spinner_shapes(shape, circles, paths);
                }
            }
            egui::Shape::Circle(circle)
                if circle.radius == 20.0 && circle.fill == Color32::from_black_alpha(128) =>
            {
                circles.push(circle.center);
            }
            egui::Shape::Path(path) => {
                paths.push((path.points.clone(), path.stroke.width, path.closed));
            }
            _ => {}
        }
    }

    fn spinner_overlay_is_painted(output: &egui::FullOutput) -> bool {
        let mut circles = Vec::new();
        let mut paths = Vec::new();
        for clipped in &output.shapes {
            collect_spinner_shapes(&clipped.shape, &mut circles, &mut paths);
        }
        circles.iter().any(|center| {
            paths.iter().any(|(points, width, closed)| {
                !*closed
                    && (*width - 3.0).abs() < 1e-3
                    && points.len() == 8
                    && points.iter().all(|point| {
                        let distance = point.distance(*center);
                        (distance - 8.0).abs() < 0.5
                    })
            })
        })
    }

    #[test]
    fn viewport_state_is_synced_and_fullscreen_owns_maximize() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.maximized = true;
        shell.fullscreen = true;
        let output = frame_output(&context, &mut shell, 0.0, Vec::new(), (None, None));
        assert!(shell.maximized);
        assert!(shell.fullscreen);
        assert!(
            window_commands(&output).is_empty(),
            "{:?}",
            window_commands(&output)
        );

        let output = frame_output(
            &context,
            &mut shell,
            0.1,
            Vec::new(),
            (Some(false), Some(true)),
        );
        assert!(!shell.maximized);
        assert!(shell.fullscreen);
        assert!(
            window_commands(&output).is_empty(),
            "{:?}",
            window_commands(&output)
        );

        let output = frame_output(&context, &mut shell, 0.2, Vec::new(), (Some(false), None));
        assert!(!shell.maximized);
        assert!(shell.fullscreen);
        assert!(
            window_commands(&output).is_empty(),
            "{:?}",
            window_commands(&output)
        );

        // Fullscreen owns the geometry: the header maximize control is inert.
        let maximize = egui::pos2(1215.0, 26.0);
        let _ = frame_output(
            &context,
            &mut shell,
            0.3,
            vec![Event::PointerMoved(maximize)],
            (Some(false), Some(true)),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            0.35,
            pointer(maximize, true),
            (Some(false), Some(true)),
        );
        let output = frame_output(
            &context,
            &mut shell,
            0.4,
            pointer(maximize, false),
            (Some(false), Some(true)),
        );
        assert!(!shell.maximized);
        assert!(shell.fullscreen);
        assert!(
            !viewport_commands(&output)
                .iter()
                .any(|command| matches!(command, ViewportCommand::Maximized(_))),
            "{:?}",
            viewport_commands(&output)
        );
    }

    #[test]
    fn header_window_controls_toggle_maximize_restore_minimize_and_close() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        frame_output(&context, &mut shell, 0.0, Vec::new(), (None, None));

        let maximize = egui::pos2(1215.0, 26.0);
        let _ = frame_output(
            &context,
            &mut shell,
            0.1,
            vec![Event::PointerMoved(maximize)],
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            0.15,
            pointer(maximize, true),
            (None, None),
        );
        let output = frame_output(
            &context,
            &mut shell,
            0.2,
            pointer(maximize, false),
            (None, None),
        );
        assert!(shell.maximized);
        assert!(
            viewport_commands(&output).contains(&ViewportCommand::Maximized(true)),
            "{:?}",
            viewport_commands(&output)
        );

        let output = frame_output(&context, &mut shell, 0.25, Vec::new(), (None, None));
        let text = shape_text_of(&output);
        assert!(text.contains('\u{e09e}'), "{text}");
        assert!(!text.contains('\u{e167}'), "{text}");

        // Moving after the click and then resting lets the Restore tooltip show.
        let _ = frame_output(
            &context,
            &mut shell,
            0.3,
            vec![Event::PointerMoved(egui::pos2(902.0, 26.0))],
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            0.35,
            vec![Event::PointerMoved(maximize)],
            (None, None),
        );
        let _ = frame_output(&context, &mut shell, 1.0, Vec::new(), (None, None));
        let output = frame_output(&context, &mut shell, 1.01, Vec::new(), (None, None));
        let text = shape_text_of(&output);
        assert!(text.contains("Restore"), "{text}");

        let minimize = egui::pos2(1177.0, 26.0);
        let _ = frame_output(
            &context,
            &mut shell,
            1.1,
            vec![Event::PointerMoved(minimize)],
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            1.15,
            pointer(minimize, true),
            (None, None),
        );
        let output = frame_output(
            &context,
            &mut shell,
            1.2,
            pointer(minimize, false),
            (None, None),
        );
        assert!(
            viewport_commands(&output).contains(&ViewportCommand::Minimized(true)),
            "{:?}",
            viewport_commands(&output)
        );
        assert!(shell.maximized);

        let _ = frame_output(
            &context,
            &mut shell,
            1.4,
            vec![Event::PointerMoved(maximize)],
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            1.45,
            pointer(maximize, true),
            (None, None),
        );
        let output = frame_output(
            &context,
            &mut shell,
            1.5,
            pointer(maximize, false),
            (None, None),
        );
        assert!(!shell.maximized);
        assert!(
            viewport_commands(&output).contains(&ViewportCommand::Maximized(false)),
            "{:?}",
            viewport_commands(&output)
        );
        let output = frame_output(&context, &mut shell, 1.55, Vec::new(), (None, None));
        let text = shape_text_of(&output);
        assert!(text.contains('\u{e167}'), "{text}");
        assert!(!text.contains('\u{e09e}'), "{text}");

        let _ = frame_output(
            &context,
            &mut shell,
            1.6,
            vec![Event::PointerMoved(egui::pos2(902.0, 26.0))],
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            1.65,
            vec![Event::PointerMoved(maximize)],
            (None, None),
        );
        let _ = frame_output(&context, &mut shell, 2.3, Vec::new(), (None, None));
        let output = frame_output(&context, &mut shell, 2.31, Vec::new(), (None, None));
        let text = shape_text_of(&output);
        assert!(text.contains("Maximize"), "{text}");

        let close = egui::pos2(1253.0, 26.0);
        let _ = frame_output(
            &context,
            &mut shell,
            2.4,
            vec![Event::PointerMoved(close)],
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            2.45,
            pointer(close, true),
            (None, None),
        );
        let output = frame_output(
            &context,
            &mut shell,
            2.5,
            pointer(close, false),
            (None, None),
        );
        assert!(
            viewport_commands(&output).contains(&ViewportCommand::Close),
            "{:?}",
            viewport_commands(&output)
        );
    }

    #[test]
    fn titlebar_drag_starts_window_drag_and_double_click_toggles_maximize() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        frame_output(&context, &mut shell, 0.0, Vec::new(), (None, None));

        let strip = egui::pos2(902.0, 26.0);
        let _ = frame_output(
            &context,
            &mut shell,
            0.1,
            vec![Event::PointerMoved(strip)],
            (None, None),
        );
        let output = frame_output(
            &context,
            &mut shell,
            0.15,
            pointer(strip, true),
            (None, None),
        );
        assert!(
            !viewport_commands(&output).contains(&ViewportCommand::StartDrag),
            "{:?}",
            viewport_commands(&output)
        );
        let output = frame_output(
            &context,
            &mut shell,
            0.2,
            vec![Event::PointerMoved(egui::pos2(950.0, 26.0))],
            (None, None),
        );
        assert!(
            viewport_commands(&output).contains(&ViewportCommand::StartDrag),
            "{:?}",
            viewport_commands(&output)
        );
        let _ = frame_output(
            &context,
            &mut shell,
            0.25,
            pointer(egui::pos2(950.0, 26.0), false),
            (None, None),
        );
        assert!(!shell.maximized);

        let _ = frame_output(
            &context,
            &mut shell,
            1.0,
            vec![Event::PointerMoved(strip)],
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            1.05,
            pointer(strip, true),
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            1.1,
            pointer(strip, false),
            (None, None),
        );
        let _ = frame_output(
            &context,
            &mut shell,
            1.15,
            pointer(strip, true),
            (None, None),
        );
        let output = frame_output(
            &context,
            &mut shell,
            1.2,
            pointer(strip, false),
            (None, None),
        );
        assert!(shell.maximized);
        assert!(
            viewport_commands(&output).contains(&ViewportCommand::Maximized(true)),
            "{:?}",
            viewport_commands(&output)
        );
    }

    #[test]
    fn resize_handles_hover_and_begin_resize_and_disable_when_maximized_or_fullscreen() {
        use egui::CursorIcon;
        use egui::viewport::ResizeDirection as Direction;

        let cases = [
            (
                egui::pos2(2.0, 400.0),
                CursorIcon::ResizeHorizontal,
                Direction::West,
            ),
            (
                egui::pos2(600.0, 2.0),
                CursorIcon::ResizeVertical,
                Direction::North,
            ),
            (
                egui::pos2(6.0, 6.0),
                CursorIcon::ResizeNwSe,
                Direction::NorthWest,
            ),
            (
                egui::pos2(1270.0, 6.0),
                CursorIcon::ResizeNeSw,
                Direction::NorthEast,
            ),
        ];
        for (pos, cursor, direction) in cases {
            let context = egui::Context::default();
            let mut shell = Shell::new(feed());
            frame_output(&context, &mut shell, 0.0, Vec::new(), (None, None));
            let hovered = frame_output(
                &context,
                &mut shell,
                0.05,
                vec![Event::PointerMoved(pos)],
                (None, None),
            );
            assert_eq!(
                hovered.platform_output.cursor_icon, cursor,
                "hover at {pos:?}"
            );
            let press = frame_output(&context, &mut shell, 0.1, pointer(pos, true), (None, None));
            assert!(
                viewport_commands(&press).contains(&ViewportCommand::BeginResize(direction)),
                "{pos:?}: {:?}",
                viewport_commands(&press)
            );
            assert_eq!(press.platform_output.cursor_icon, cursor, "drag at {pos:?}");
            let _ = frame_output(
                &context,
                &mut shell,
                0.15,
                pointer(pos, false),
                (None, None),
            );
        }

        for viewport in [(Some(true), None), (Some(false), Some(true))] {
            let context = egui::Context::default();
            let mut shell = Shell::new(feed());
            frame_output(&context, &mut shell, 0.0, Vec::new(), viewport);
            let pos = egui::pos2(2.0, 400.0);
            let hovered = frame_output(
                &context,
                &mut shell,
                0.05,
                vec![Event::PointerMoved(pos)],
                viewport,
            );
            assert_ne!(
                hovered.platform_output.cursor_icon,
                CursorIcon::ResizeHorizontal,
                "{viewport:?}"
            );
            let press = frame_output(&context, &mut shell, 0.1, pointer(pos, true), viewport);
            assert!(
                !viewport_commands(&press)
                    .iter()
                    .any(|command| matches!(command, ViewportCommand::BeginResize(_))),
                "{viewport:?}: {:?}",
                viewport_commands(&press)
            );
            let _ = frame_output(&context, &mut shell, 0.15, pointer(pos, false), viewport);
        }
    }

    #[test]
    fn buffering_spinner_overlays_poster_until_first_decoded_frame() {
        let context = egui::Context::default();
        let mut shell = Shell::new(feed());
        shell.set_language(Language::En);
        let id = "7697248772358769938";
        let mut snapshot = playback_snapshot(id, 0.0, 3.066, true);
        snapshot.buffering = true;
        shell.set_playback_ui(Some(snapshot));

        let output = frame_output(&context, &mut shell, 0.0, Vec::new(), (None, None));
        assert!(spinner_overlay_is_painted(&output));
        let text = shape_text_of(&output);
        assert!(text.contains("Loading video"), "{text}");
        assert!(shell.art.contains_key(id));

        // A real decoded frame replaces the poster and its spinner overlay even
        // while the engine still reports buffering.
        let pixels = [10, 20, 30, 255].repeat(16);
        assert!(shell.set_card_video_frame(id, 4, 4, pixels, 0));
        let output = frame_output(&context, &mut shell, 0.05, Vec::new(), (None, None));
        assert!(!spinner_overlay_is_painted(&output));
        assert!(shell.video_frames.contains_key(id));
        let text = shape_text_of(&output);
        assert!(!text.contains("Loading video"), "{text}");
    }
}

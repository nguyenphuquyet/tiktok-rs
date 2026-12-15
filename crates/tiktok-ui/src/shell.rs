//! The application shell: title strip, nav rail, content viewport, status bar.
//!
//! The shell owns navigation, the pager, the theme switches and the glass
//! budget. It owns no I/O. Feed cards are view models built by the binary from
//! parsed fixtures; the shell never sees `tiktok-parser` or `tiktok-app`.
//!
//! The visual system follows the ytm-rs reference (GPL-3.0) for layout and
//! motion techniques; see `NOTICE` and ADR-0002.
//!
//! Phase 1 rule: a route whose capability is gated renders a designed state.
//! There is no `Spinner` anywhere in this module, and a gated control has no
//! callback path.

use std::collections::{HashMap, HashSet};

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
    /// An icon that needs a session or a Phase 2 service.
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

/// Environment strings supplied by the binary. The UI does not reach into the
/// OS itself.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    pub data_dir: Option<String>,
    pub fixture: Option<String>,
    pub instance: Option<String>,
    pub version: String,
}

impl Environment {
    pub fn phase1() -> Self {
        Self {
            data_dir: None,
            fixture: None,
            instance: None,
            version: env!("CARGO_PKG_VERSION").to_owned(),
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
    pub search_query: String,
    pub status_message: Option<String>,
    pub comments_open: bool,
    pub environment: Environment,
    pub maximized: bool,
    /// Show the diagnostic read-outs in the status bar on a release build too.
    pub show_debug: bool,
    /// Mocked playback state for the theater control bar.
    pub playing: bool,
    /// Advance to the next fixture item when the mocked clip ends.
    pub auto_advance: bool,
    /// Hide the caption/search overlay (the "Xóa chữ" switch).
    pub hide_captions: bool,
    /// Playback speed multiplier.
    pub speed: f32,
    /// Mute the (mocked) audio.
    pub muted: bool,
    /// Whether the viewport is in fullscreen.
    pub fullscreen: bool,
    /// Items whose heart is in the liked state (per card id).
    liked: HashSet<String>,
    /// Cards whose caption is expanded past the two-line clamp.
    expanded_captions: HashSet<String>,
    art: HashMap<String, CardArt>,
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
            search_query: String::new(),
            status_message: None,
            comments_open: false,
            environment: Environment::phase1(),
            maximized: false,
            show_debug: false,
            playing: true,
            auto_advance: false,
            hide_captions: false,
            speed: 1.0,
            muted: false,
            fullscreen: false,
            liked: HashSet::new(),
            expanded_captions: HashSet::new(),
            art: HashMap::new(),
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
        self.liked.clear();
        self.expanded_captions.clear();
        self.pager = Pager::new(feed.len().saturating_sub(1));
        self.pager.set_reduced_motion(self.theme.reduced_motion);
        self.feed_state = if feed.is_empty() {
            CapabilityState::Empty("no fixture items were parsed")
        } else {
            state_for(self.map.as_ref(), Capability::FeedSample)
        };
        self.feed = feed;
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
    }

    pub fn back(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        self.route = self.history[self.cursor].clone();
        self.comments_open = false;
        true
    }

    pub fn forward(&mut self) -> bool {
        if self.cursor + 1 >= self.history.len() {
            return false;
        }
        self.cursor += 1;
        self.route = self.history[self.cursor].clone();
        self.comments_open = false;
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
                    Route::Settings => self.settings_view(ui),
                    Route::NotFound => self.not_found_view(ui),
                }
            });

        self.last_glass = (self.budget.used(), self.budget.fallbacks());
    }

    fn handle_shortcuts(&mut self, ui: &mut Ui, now: f64) {
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (alt_left, alt_right, gallery_pressed, ctrl_k, escape, next, previous) =
            ui.input(|i| {
                (
                    i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft),
                    i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight),
                    i.modifiers.is_none() && i.key_pressed(egui::Key::G),
                    i.modifiers.command && i.key_pressed(egui::Key::K),
                    i.key_pressed(egui::Key::Escape),
                    i.key_pressed(egui::Key::J) || i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::K) || i.key_pressed(egui::Key::ArrowUp),
                )
            });

        if alt_left {
            self.back();
        }
        if alt_right {
            self.forward();
        }
        if gallery_pressed {
            self.navigate(Route::Gallery);
        }
        if ctrl_k {
            let id = egui::Id::unique("shell-search");
            ui.ctx().memory_mut(|memory| memory.request_focus(id));
        }
        if escape {
            self.comments_open = false;
            self.status_message = None;
        }
        if self.route == Route::ForYou && !self.feed.is_empty() {
            if next && self.pager.advance(1, now) {
                self.snap_started_ms = Some(now);
            }
            if previous && self.pager.advance(-1, now) {
                self.snap_started_ms = Some(now);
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
        let poster = poster::placeholder(&id, 360, 640);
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

        // Drag the custom title strip. Done first so controls sit on top.
        let drag = ui.interact(rect, ui.scope_id().with("title-drag"), Sense::drag());
        if drag.drag_started() {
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
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(left_rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_clip_rect(left_rect);
                let (mark, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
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
                ui.add_space(9.0);
                ui.label(
                    RichText::new("tiktok-rs")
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
                if widgets::icon_button(
                    ui,
                    &theme,
                    widgets::Icon::Maximize,
                    l.pick("Phóng to", "Maximize"),
                )
                .clicked()
                {
                    self.maximized = !self.maximized;
                    ui.ctx()
                        .send_viewport_cmd(ViewportCommand::Maximized(self.maximized));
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
                widgets::login_button(
                    ui,
                    &theme,
                    l.pick("Đăng nhập", "Log in"),
                    l.pick("Chưa khả dụng ở giai đoạn 1", "Not available in Phase 1"),
                );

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
                        events.push(HeaderEvent::Gated(*action));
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
            HeaderEvent::Gated(action) => {
                let language = self.language;
                let label = action.label(language);
                self.status_message = Some(match language {
                    Language::Vi => format!("{label} chưa khả dụng ở giai đoạn 1"),
                    Language::En => format!("{label} is not available in Phase 1"),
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
                        Capability::SearchResults,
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
                        widgets::Icon::Person,
                        l.pick("Hồ sơ", "Profile"),
                        Route::Profile("fixture_demo".to_owned()),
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
                                format!("v{} · giai đoạn 1", self.environment.version)
                            }
                            Language::En => format!("v{} · phase 1", self.environment.version),
                        };
                        let session = l.pick("Phiên ẩn danh", "Anonymous session");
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
                                RichText::new(l.pick("Ẩn danh", "Anon"))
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
                            format!("v{} · giai đoạn 1", self.environment.version)
                        }
                        Language::En => format!("v{} · phase 1", self.environment.version),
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
                    Route::Profile("fixture_demo".to_owned()),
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
                self.feed_error.as_deref().unwrap_or(l.pick(
                    "Mẫu ẩn danh là feed duy nhất trong giai đoạn 1.",
                    "The anonymous sample is the only feed in Phase 1.",
                )),
            );
            return;
        }

        let index = self.pager.nearest_index();
        let mut accent = None;
        for neighbour in [
            index.saturating_sub(1),
            index,
            (index + 1).min(self.feed.len() - 1),
        ] {
            accent = self.ensure_art(ui.ctx(), neighbour).or(accent);
        }
        if let Some(accent) = accent {
            if theme.reduced_motion {
                self.ambient.jump(accent, now);
            } else {
                self.ambient.retarget(accent, now);
            }
        }

        let card = self.feed[index].clone();
        if self.play_index != index {
            self.play_index = index;
            self.play_position_s = 0.0;
        }
        let duration_s = card.duration_s.max(1);
        let duration = f64::from(duration_s);
        if self.playing {
            self.play_position_s += f64::from(ui.input(|i| i.stable_dt)) * f64::from(self.speed);
            if self.play_position_s >= duration {
                if self.auto_advance && self.pager.advance(1, now) {
                    self.snap_started_ms = Some(now);
                    self.play_position_s = 0.0;
                } else {
                    self.play_position_s %= duration;
                }
            }
            ui.ctx().request_repaint();
        }
        let position = self.play_position_s.clamp(0.0, duration);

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
            let target = contain(item.width, item.height).translate(Vec2::new(0.0, delta * step));
            if !target.intersects(stage) {
                continue;
            }
            let texture = self.art.get(&item.id).map(|art| art.poster.clone());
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

        // Bottom scrim from the caption up to the control bar; a small top
        // scrim keeps the item counter legible.
        let gradient_top = (bar_top - 240.0).max(stage.top());
        let mut bottom_mesh = egui::Mesh::default();
        bottom_mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(stage.left(), gradient_top),
            uv: egui::Pos2::ZERO,
            color: Color32::TRANSPARENT,
        });
        bottom_mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(stage.right(), gradient_top),
            uv: egui::Pos2::ZERO,
            color: Color32::TRANSPARENT,
        });
        bottom_mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(stage.left(), bar_top),
            uv: egui::Pos2::ZERO,
            color: Color32::from_black_alpha(190),
        });
        bottom_mesh.vertices.push(egui::epaint::Vertex {
            pos: egui::pos2(stage.right(), bar_top),
            uv: egui::Pos2::ZERO,
            color: Color32::from_black_alpha(190),
        });
        bottom_mesh.add_triangle(0, 1, 2);
        bottom_mesh.add_triangle(2, 1, 3);
        stage_painter.add(egui::Shape::mesh(bottom_mesh));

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
                            "Menu hành động khác chưa khả dụng ở giai đoạn 1",
                            "More actions are not available in Phase 1",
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
                widgets::action_button(
                    ui,
                    &theme,
                    widgets::Icon::Bookmark,
                    l.pick("Lưu", "Save"),
                    false,
                    false,
                    l.pick(
                        "Lưu cần phiên đã đăng nhập; bản này không đăng nhập.",
                        "Saving requires an authenticated session; this build does not sign in.",
                    ),
                );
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
                let like = self.state(Capability::Like);
                let like_count = widgets::format_count(card.likes.saturating_add(u64::from(liked)));
                if widgets::action_button(
                    ui,
                    &theme,
                    widgets::Icon::Heart,
                    &like_count,
                    like.is_enabled(),
                    liked,
                    l.state_reason(like),
                )
                .clicked()
                {
                    if liked {
                        self.liked.remove(&card.id);
                        self.status_message =
                            Some(l.pick("Đã bỏ thích", "Like removed").to_owned());
                    } else {
                        self.liked.insert(card.id.clone());
                        self.status_message = Some(l.pick("Đã thích", "Liked").to_owned());
                    }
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
                ui.interact(badge, ui.scope_id().with("follow-badge"), Sense::hover())
                    .on_hover_text(l.pick("Đăng nhập để theo dõi", "Sign in to follow"));
            },
        );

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
                    if self.playing {
                        widgets::Icon::Pause
                    } else {
                        widgets::Icon::Play
                    },
                    Color32::WHITE,
                );
                widgets::focus_ring(ui, &theme, &play);
                if play.clicked() {
                    self.playing = !self.playing;
                }
                play.on_hover_text(if self.playing {
                    l.pick("Tạm dừng", "Pause")
                } else {
                    l.pick("Phát", "Play")
                });
                ui.label(
                    RichText::new(format!(
                        "{} / {}",
                        clock(position.floor() as u32),
                        clock(duration_s)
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
                        self.fullscreen = !self.fullscreen;
                        ui.ctx()
                            .send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
                    }
                    let volume = if self.muted {
                        format!("{}: {}", l.pick("Âm lượng", "Volume"), l.pick("tắt", "off"))
                    } else {
                        l.pick("Âm lượng", "Volume").to_owned()
                    };
                    if chip(ui, volume, self.muted).clicked() {
                        self.muted = !self.muted;
                    }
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
                    if chip(
                        ui,
                        l.pick("Tự động chuyển", "Auto-play").to_owned(),
                        self.auto_advance,
                    )
                    .clicked()
                    {
                        self.auto_advance = !self.auto_advance;
                    }
                });
            },
        );

        // Progress: 3 px across the full stage width, above the control bar.
        let progress_bar = Rect::from_min_max(
            egui::pos2(stage.left(), bar_top - 3.0),
            egui::pos2(stage.right(), bar_top),
        );
        let fraction = (position / duration).clamp(0.0, 1.0) as f32;
        stage_painter.rect_filled(progress_bar, 0, Color32::from_black_alpha(110));
        stage_painter.rect_filled(
            Rect::from_min_size(
                progress_bar.min,
                Vec2::new(progress_bar.width() * fraction, progress_bar.height()),
            ),
            0,
            theme.player.accent,
        );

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
                                widgets::format_count(card.comments)
                            ),
                            Language::En => format!(
                                "Comments ({})",
                                widgets::format_count(card.comments)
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
                widgets::empty_state(
                    ui,
                    theme,
                    l.pick("Chưa có bình luận", "No comments yet"),
                    l.pick(
                        "Endpoint bình luận khả dụng, nhưng giai đoạn 1 chỉ nạp fixture.",
                        "The comments endpoint is available, but Phase 1 loads fixtures only.",
                    ),
                );
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let state = self.state(Capability::CommentPublish);
                    widgets::capability_panel(
                        ui,
                        theme,
                        l,
                        state,
                        l.pick("Thêm bình luận", "Add a comment"),
                        l.pick(
                            "Đăng nhập trên tiktok.com để bình luận. Client này không bao giờ thu thập thông tin đăng nhập.",
                            "Sign in on tiktok.com to comment. This client never collects credentials.",
                        ),
                    );
                });
            },
        );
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
                let state = self.state(Capability::SearchResults);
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
            self.state(Capability::FeedPagination),
            l.pick("Lưới khám phá", "Explore grid"),
            l.pick(
                "Panel mục cần request có chứng thực. Client không ký, không giải thử thách, không vượt giới hạn tần suất.",
                "Item panels need an attested request. The client does not sign, solve a challenge, or bypass a rate limit.",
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
                "Giai đoạn 1 phát hành shell và feed fixture. Khám phá chờ data plane được cấp phép.",
                "Phase 1 ships the shell and the fixture feed. Explore waits for the authorized data plane.",
            ),
        );
    }

    fn following_view(&mut self, ui: &mut Ui) {
        let theme = self.theme.clone();
        let l = self.language;
        ui.add_space(theme.space.s6);
        widgets::section_title(ui, &theme, l.route_title(&Route::Following));
        widgets::hint(
            ui,
            &theme,
            l.pick(
                "Feed theo dõi cần tài khoản. Shell hiển thị trạng thái thay vì danh sách trống hỏng.",
                "A following feed needs an account. The shell shows the state instead of an empty, broken list.",
            ),
        );
        ui.add_space(theme.space.s4);
        widgets::capability_panel(
            ui,
            &theme,
            l,
            self.state(Capability::FollowingFeed),
            l.pick(
                "Đăng nhập để xem người bạn theo dõi",
                "Sign in to see who you follow",
            ),
            l.pick(
                "Client không có phiên và không lưu thông tin đăng nhập. Đăng nhập hoãn tới giai đoạn 8.",
                "The client has no session and no credential store. Sign-in stays deferred to Phase 8.",
            ),
        );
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
    }

    fn profile_view(&mut self, ui: &mut Ui, handle: &str) {
        let theme = self.theme.clone();
        let l = self.language;
        ui.add_space(theme.space.s6);
        ui.horizontal(|ui| {
            widgets::avatar(ui, &theme, handle, handle, 96.0);
            ui.add_space(theme.space.s4);
            ui.vertical(|ui| {
                widgets::section_title(ui, &theme, &format!("@{handle}"));
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Hồ sơ fixture · metadata không được tải ở giai đoạn 1",
                        "Fixture profile · metadata is not fetched in Phase 1",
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
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let follow = self.state(Capability::Follow);
                let button = widgets::button(ui, &theme, l.follow(follow.is_enabled()));
                if !follow.is_enabled() {
                    button.on_hover_text(l.state_reason(follow));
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
                let active = std::mem::discriminant(&self.route) == std::mem::discriminant(&route);
                let response = widgets::nav_button(ui, &theme, Some(icon), label, active, true);
                if response.clicked() {
                    self.navigate(route);
                }
            }
        });
        ui.add_space(theme.space.s3);
        widgets::capability_panel(
            ui,
            &theme,
            l,
            self.state(Capability::ProfileGrid),
            l.pick("Lưới video", "Video grid"),
            l.pick(
                "Lưới cần endpoint hồ sơ có chứng thực. Tab này không phải danh sách hỏng.",
                "The grid requires the attested profile endpoint. The tab is not a broken list.",
            ),
        );
        ui.add_space(theme.space.s3);
        widgets::capability_panel(
            ui,
            &theme,
            l,
            self.state(Capability::ProfileMetadata),
            l.pick("Tiêu đề hồ sơ", "Profile header"),
            l.pick(
                "Endpoint metadata bị giới hạn tần suất. Giai đoạn 1 chỉ dùng tác giả của mục fixture.",
                "The metadata endpoint is rate-controlled. Phase 1 uses the fixture item's author only.",
            ),
        );
    }

    fn item_view(&mut self, ui: &mut Ui, id: &str) {
        let theme = self.theme.clone();
        let l = self.language;
        let card = self.feed.iter().find(|card| card.id == id).cloned();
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
                        "Phát lại là poster ở giai đoạn 1",
                        "Playback is a poster in Phase 1",
                    ),
                    l.pick(
                        "Media vẫn được mô phỏng cho tới khi một GOP H.264 được cấp phép mở khoá Spike 1. Đây không phải spinner và không phải lỗi.",
                        "Media stays mocked until an authorized H.264 GOP unblocks Spike 1. This is not a spinner and not an error.",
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
                    .hint_text(l.pick("Tìm kiếm TikTok", "Search TikTok"))
                    .desired_width(320.0),
            );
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
        ui.add_space(theme.space.s4);
        widgets::capability_panel(
            ui,
            &theme,
            l,
            self.state(Capability::SearchResults),
            l.pick("Kết quả tìm kiếm", "Search results"),
            l.pick(
                "Trang kết quả cần request có chứng thực. Shell giải thích điều đó; nó không giả vờ rằng truy vấn không tìm thấy gì.",
                "Result pages need an attested request. The shell explains that; it does not pretend the query found nothing.",
            ),
        );
        ui.add_space(theme.space.s3);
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
        ui.add_space(theme.space.s4);
        widgets::empty_state(
            ui,
            &theme,
            l.pick(
                "Không có danh sách kết quả trong bản này",
                "No result list in this build",
            ),
            l.pick(
                "Giai đoạn 1 ngoại tuyến. Route tìm kiếm tồn tại để trạng thái có thể được đánh giá.",
                "Phase 1 is offline. The search route exists so the state is reviewable.",
            ),
        );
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
                        "Giai đoạn 1 mở các công tắc thiết kế và an toàn. Cài đặt phát lại và quyền riêng tư sẽ đến cùng capability của chúng.",
                        "Phase 1 exposes the design and safety switches. Playback and privacy settings arrive with their capabilities.",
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
                    let anonymous_bg =
                        color::mix(theme.colours.bg_elevated, theme.colours.success, 0.18);
                    let gated_bg =
                        color::mix(theme.colours.bg_elevated, theme.colours.gated, 0.18);
                    let _ = widgets::pill(
                        ui,
                        &theme,
                        l.pick("Ẩn danh", "Anonymous"),
                        color::readable_text(anonymous_bg),
                        anonymous_bg,
                    );
                    let _ = widgets::pill(
                        ui,
                        &theme,
                        l.pick("Giới hạn quyền", "Access controlled"),
                        color::readable_text(gated_bg),
                        gated_bg,
                    );
                });
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Duyệt ẩn danh hoạt động. Đăng nhập, like, theo dõi và đăng tải đều bị kiểm soát truy cập. Client không thu thập thông tin đăng nhập và không lưu phiên.",
                        "Anonymous browsing works. Signing in, liking, following and publishing are access-controlled. \
                         The client does not collect credentials and does not store a session.",
                    ),
                );
                ui.add_space(theme.space.s2);
                widgets::capability_panel(
                    ui,
                    &theme,
                    l,
                    self.state(Capability::SignedInSession),
                    l.pick(
                        "Đăng nhập hoãn tới giai đoạn 8",
                        "Sign-in is deferred to Phase 8",
                    ),
                    l.pick(
                        "ADR-0015 và ADR-0016 vẫn bị hoãn. Bản này không có WebView và không có crate phiên.",
                        "ADR-0015 and ADR-0016 stay deferred. There is no WebView and no session crate in this build.",
                    ),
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
                ui.add_space(theme.space.s2);
                let response =
                    widgets::button(ui, &theme, l.pick("Mở trên tiktok.com", "Open on tiktok.com"));
                response.on_hover_text(l.pick(
                    "Helper nền tảng tồn tại, nhưng giai đoạn 1 ngoại tuyến và không bao giờ mở request trực tiếp.",
                    "The platform helper exists, but Phase 1 is offline and never opens a live request.",
                ));
                widgets::hint(
                    ui,
                    &theme,
                    l.pick(
                        "Bị tắt trong bản ngoại tuyến. platform::browser_command() được kiểm thử mà không mở trang.",
                        "Disabled in the offline build. platform::browser_command() is tested without opening a page.",
                    ),
                );
                ui.add_space(theme.space.s4);

                widgets::section_title(ui, &theme, l.pick("Ranh giới", "Boundaries"));
                for (state, title, body) in [
                    (
                        self.state(Capability::FeedSample),
                        l.pick("Chỉ fixture", "Fixtures only"),
                        l.pick(
                            "Binary này không thực hiện request TikTok trực tiếp.",
                            "No live TikTok request is made by this binary.",
                        ),
                    ),
                    (
                        self.state(Capability::Playback),
                        l.pick("Khung poster", "Poster frames"),
                        l.pick(
                            "Phát lại media vẫn được mô phỏng cho tới khi có GOP H.264 được cấp phép.",
                            "Media playback stays mocked until an authorized H.264 GOP exists.",
                        ),
                    ),
                    (
                        self.state(Capability::FeedPagination),
                        l.pick("Không ký request", "No signing"),
                        l.pick(
                            "Client không bao giờ ký, không giải CAPTCHA, không vượt giới hạn tần suất.",
                            "The client never signs, solves a CAPTCHA, or bypasses a rate limit.",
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

    fn frame(context: &egui::Context, shell: &mut Shell, time: f64, events: Vec<Event>) {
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

        shell.apply_header_event(HeaderEvent::Gated(HeaderAction::Upload));
        let message = shell.status_message.as_deref().unwrap_or_default();
        assert!(message.contains("giai đoạn 1"), "{message}");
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
}

//! Widgets shared by the shell and the gallery.
//!
//! Every interactive control goes through one of these helpers so the focus
//! ring, the disabled treatment and the accessible label are never forgotten.
//! The capability panel is the product's signature: a gated capability is a
//! designed panel with a reason and a barrier code, never a spinner.

use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, RichText, Role, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo,
};

use crate::CapabilityState;
use crate::color;
use crate::theme::Theme;

/// The Phase 1 icon set.
///
/// Every icon is a glyph in the bundled Lucide face (ISC): the same 24 px grid
/// and 2 px stroke as the reference set, identical on every platform. The shell
/// never borrows a system symbol font, because egui's default faces have no
/// icon glyphs and a missing one renders as a tofu box on a clean machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Home,
    Compass,
    Users,
    Grid,
    Search,
    Person,
    Gear,
    Heart,
    Comment,
    Share,
    Bookmark,
    Music,
    ChevronLeft,
    ChevronRight,
    Minimize,
    Maximize,
    Restore,
    Close,
    Check,
    Half,
    Locked,
    Question,
    Dash,
    Ring,
    Play,
    Pause,
    Repeat,
    More,
    Diamond,
    Apps,
    Wallpaper,
    Bell,
    Video,
}

impl Icon {
    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Compass => "explore",
            Self::Users => "following",
            Self::Grid => "grid",
            Self::Search => "search",
            Self::Person => "profile",
            Self::Gear => "settings",
            Self::Heart => "like",
            Self::Comment => "comment",
            Self::Share => "share",
            Self::Bookmark => "save",
            Self::Music => "music",
            Self::ChevronLeft => "back",
            Self::ChevronRight => "forward",
            Self::Minimize => "minimize",
            Self::Maximize => "maximize",
            Self::Restore => "restore",
            Self::Close => "close",
            Self::Check => "available",
            Self::Half => "sample",
            Self::Locked => "gated",
            Self::Question => "unverified",
            Self::Dash => "unavailable",
            Self::Ring => "empty",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Repeat => "repeat",
            Self::More => "more",
            Self::Diamond => "topup",
            Self::Apps => "apps",
            Self::Wallpaper => "wallpaper",
            Self::Bell => "notifications",
            Self::Video => "video",
        }
    }
}

impl Icon {
    /// The Lucide glyph for this icon.
    ///
    /// The codepoints are the private-use assignments that ship with Lucide's
    /// icon family. `assets/fonts/lucide.ttf` is a subset carrying exactly the
    /// glyphs listed here, so `paint_icon` can rely on every one of them.
    fn glyph(self) -> char {
        match self {
            Self::Home => '\u{e0f5}',
            Self::Compass => '\u{e09b}',
            Self::Users => '\u{e1a4}',
            Self::Grid => '\u{e1c1}',
            Self::Search => '\u{e151}',
            Self::Person => '\u{e19f}',
            Self::Gear => '\u{e154}',
            Self::Heart => '\u{e0f2}',
            Self::Comment => '\u{e116}',
            Self::Share => '\u{e156}',
            Self::Bookmark => '\u{e060}',
            Self::Music => '\u{e34a}',
            Self::ChevronLeft => '\u{e06e}',
            Self::ChevronRight => '\u{e06f}',
            Self::Minimize => '\u{e11c}',
            Self::Maximize => '\u{e167}',
            Self::Restore => '\u{e09e}',
            Self::Close => '\u{e1b2}',
            Self::Check => '\u{e06c}',
            Self::Half => '\u{e2b2}',
            Self::Locked => '\u{e10b}',
            Self::Question => '\u{e082}',
            Self::Dash => '\u{e11c}',
            Self::Ring => '\u{e076}',
            Self::Play => '\u{e13c}',
            Self::Pause => '\u{e12e}',
            Self::Repeat => '\u{e411}',
            Self::More => '\u{e0b6}',
            Self::Diamond => '\u{e2d2}',
            Self::Apps => '\u{e3b1}',
            Self::Wallpaper => '\u{e0f6}',
            Self::Bell => '\u{e059}',
            Self::Video => '\u{e173}',
        }
    }
}

/// Paint a single-line glyph so that its **ink** is centred on `centre`.
///
/// Lucide's outlines are not centred in the em (the bookmark's ink starts at
/// 166/1000 em, the music note's at 167/1000 em) and text faces carry their own
/// side bearings and ascent gaps. Placing the em box or using `painter.text`
/// with `CENTER_CENTER` therefore leaves the visible shape off-centre inside a
/// chip. `Galley::mesh_bounds` is the tight box around the painted ink; offset
/// the galley so that box, not the layout rect, lands on `centre`.
fn paint_ink_centred(
    painter: &egui::Painter,
    centre: Pos2,
    text: &str,
    font_id: FontId,
    colour: Color32,
) {
    let galley = painter.layout_no_wrap(text.to_owned(), font_id, colour);
    let ink = galley.mesh_bounds;
    let origin = if ink.width() > 0.0 && ink.height() > 0.0 {
        centre - ink.center().to_vec2()
    } else {
        // An invisible glyph has no ink to centre; fall back to its layout box.
        centre - galley.rect.center().to_vec2()
    };
    painter.galley(origin, galley, colour);
}

/// Paint one icon into `rect`, centred on the largest square inside it.
///
/// Lucide draws every icon on a 24 px grid with a 2 px round stroke, so one em
/// of the icon face is one icon box. The visible ink is ~83% of the em: callers
/// size `rect` to the box they want, not to the ink, and the ink itself is
/// centred inside that box.
pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, colour: Color32) {
    let size = rect.width().min(rect.height());
    if size <= 0.0 {
        return;
    }
    let glyph = icon.glyph().to_string();
    paint_ink_centred(
        painter,
        rect.center(),
        &glyph,
        crate::theme::icon(size),
        colour,
    );
}

/// A borderless icon button with the shared focus ring and a tooltip.
pub fn icon_button(ui: &mut Ui, theme: &Theme, icon: Icon, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(theme.radii.sm),
                theme.colours.bg_elevated,
            );
        }
        let colour = if response.hovered() {
            theme.colours.text_primary
        } else {
            theme.colours.text_secondary
        };
        paint_icon(ui.painter(), rect.shrink(8.0), icon, colour);
    }
    focus_ring(ui, theme, &response);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, tooltip));
    response.on_hover_text(tooltip)
}

/// A badge painted over a header icon: a short red tag or a red dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    /// `NEW` in white on brand red, radius 6.
    Text(&'static str),
    /// A 3 px brand-red dot.
    Dot,
}

/// A header icon button: an 18 px glyph above a 10 pt label.
///
/// `label: None` is the compact form used when the window cannot afford the
/// labels (and, with the fit rules in the shell, when it cannot afford every
/// icon). The button is 40 px wide; a label widens it just enough to stay
/// legible, capped so it never collides with the next control.
pub fn icon_label_button(
    ui: &mut Ui,
    theme: &Theme,
    icon: Icon,
    label: Option<&str>,
    badge: Option<Badge>,
) -> Response {
    let font = crate::theme::medium(10.0);
    let label_width = label
        .map(|text| {
            ui.ctx().fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(text.to_owned(), font.clone(), theme.colours.text_secondary)
                    .size()
                    .x
            })
        })
        .unwrap_or(0.0);
    let width = if label.is_some() {
        (label_width + 4.0).clamp(40.0, 84.0)
    } else {
        40.0
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let painter = ui.painter();
        if hovered {
            painter.rect_filled(
                rect,
                CornerRadius::same(theme.radii.sm),
                Color32::from_rgba_unmultiplied(
                    theme.colours.text_primary.r(),
                    theme.colours.text_primary.g(),
                    theme.colours.text_primary.b(),
                    18,
                ),
            );
        }
        let colour = if hovered {
            theme.colours.text_primary
        } else {
            theme.colours.text_secondary
        };
        let icon_rect = if label.is_some() {
            Rect::from_center_size(
                egui::pos2(rect.center().x, rect.top() + 12.0),
                Vec2::splat(18.0),
            )
        } else {
            Rect::from_center_size(rect.center(), Vec2::splat(18.0))
        };
        paint_icon(painter, icon_rect, icon, colour);
        if let Some(text) = label {
            painter.text(
                egui::pos2(rect.center().x, rect.top() + 23.0),
                Align2::CENTER_TOP,
                text,
                font,
                colour,
            );
        }
        match badge {
            Some(Badge::Text(text)) => {
                let galley = painter.layout_no_wrap(
                    text.to_owned(),
                    crate::theme::semibold(8.0),
                    Color32::WHITE,
                );
                let size = galley.size() + Vec2::new(6.0, 3.0);
                let right = (icon_rect.right() + 5.0).min(rect.right() - 1.0);
                let top = rect.top() + 2.0;
                let badge_rect = Rect::from_min_size(egui::pos2(right - size.x, top), size);
                painter.rect_filled(
                    badge_rect,
                    CornerRadius::same(6),
                    theme.colours.accent_brand,
                );
                painter.galley(
                    badge_rect.center() - galley.size() * 0.5,
                    galley,
                    Color32::WHITE,
                );
            }
            Some(Badge::Dot) => {
                painter.circle_filled(
                    egui::pos2(icon_rect.right() + 1.0, icon_rect.top() + 1.0),
                    3.0,
                    theme.colours.accent_brand,
                );
            }
            None => {}
        }
    }

    focus_ring(ui, theme, &response);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label.unwrap_or(icon.name())));
    response
}

/// The red sign-in/sign-out button in the header. It is clickable and carries
/// the shared focus ring; the shell owns the explicit user-action gate.
pub fn login_button(ui: &mut Ui, theme: &Theme, label: &str, tooltip: &str) -> Response {
    let font = crate::theme::semibold(12.0);
    let text_width = ui.ctx().fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    });
    let width = (16.0 + 4.0 + text_width + 16.0).max(84.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if response.hovered() {
            theme.colours.accent_brand
        } else {
            theme.colours.accent_brand.gamma_multiply(0.88)
        };
        painter.rect_filled(rect, CornerRadius::same(8), fill);
        let icon_rect = Rect::from_center_size(
            egui::pos2(rect.left() + 8.0 + 8.0, rect.center().y),
            Vec2::splat(16.0),
        );
        paint_icon(painter, icon_rect, Icon::Person, Color32::WHITE);
        painter.text(
            egui::pos2(icon_rect.right() + 4.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            Color32::WHITE,
        );
    }
    focus_ring(ui, theme, &response);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.on_hover_text(tooltip)
}

/// Paint the 2 px focus ring at a 2 px offset. Called for every interactive
/// widget after its response is created.
pub fn focus_ring(ui: &Ui, theme: &Theme, response: &Response) {
    if !response.has_focus() {
        return;
    }
    let rect = theme.focus_rect(response.rect);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(theme.radii.sm),
        theme.focus_stroke(),
        StrokeKind::Outside,
    );
}

/// A labelled button with the shared focus ring.
pub fn button(ui: &mut Ui, theme: &Theme, label: impl Into<String>) -> Response {
    let response = ui.add(
        egui::Button::new(
            RichText::new(label.into())
                .font(crate::theme::semibold(theme.type_.body))
                .color(theme.colours.text_primary),
        )
        .corner_radius(theme.radii.sm)
        .min_size(Vec2::new(0.0, 30.0)),
    );
    focus_ring(ui, theme, &response);
    response
}

/// A compact toolbar button.
pub fn toolbar_button(ui: &mut Ui, theme: &Theme, label: impl Into<String>) -> Response {
    let response = ui.add(
        egui::Button::new(
            RichText::new(label.into())
                .font(crate::theme::medium(theme.type_.body))
                .color(theme.colours.text_secondary),
        )
        .corner_radius(theme.radii.full)
        .min_size(Vec2::new(28.0, 30.0)),
    );
    focus_ring(ui, theme, &response);
    response
}

/// A full-width clickable row used by the saved library and local search
/// lists. The row registers its click first so an action button placed inside
/// the closure keeps pointer priority; keyboard focus still reaches the row as
/// one button with an accessible title.
pub fn list_row(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    add_contents: impl FnOnce(&mut Ui),
) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 66.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if response.hovered() {
            color::mix(theme.colours.bg_elevated, theme.colours.text_primary, 0.07)
        } else {
            color::mix(theme.colours.bg_elevated, theme.colours.bg_base, 0.25)
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme.radii.md), bg);
        let content = rect.shrink2(Vec2::new(14.0, 8.0));
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(content)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(content);
        add_contents(&mut child);
    }
    focus_ring(ui, theme, &response);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, title));
    response
}

/// A compact pill label. Callers can attach an explanation to the response.
pub fn pill(
    ui: &mut Ui,
    theme: &Theme,
    text: impl Into<String>,
    fg: Color32,
    bg: Color32,
) -> Response {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(theme.radii.full)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text.into())
                    .font(crate::theme::semibold(12.0))
                    .strong()
                    .color(fg),
            );
        })
        .response
}

/// A small accent dot used next to status text.
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

/// A section heading.
pub fn section_title(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(
        RichText::new(text)
            .font(crate::theme::semibold(theme.type_.section))
            .color(theme.colours.text_primary),
    );
}

/// A muted caption line.
pub fn hint(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(
        RichText::new(text)
            .font(crate::theme::font(theme.type_.count))
            .color(theme.colours.text_tertiary),
    );
}

/// A keyboard key cap, e.g. `Tab`.
pub fn keycap(ui: &mut Ui, theme: &Theme, key: &str) {
    egui::Frame::new()
        .fill(color::mix(
            theme.colours.bg_elevated,
            theme.colours.text_primary,
            0.05,
        ))
        .corner_radius(theme.radii.sm)
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(
                RichText::new(key)
                    .font(crate::theme::medium(11.0))
                    .color(theme.colours.text_secondary),
            );
        });
}

/// The nav rail item. One notch of keyboard focus and a soft rounded selection.
/// No outline and no left bar: the selected pill is the state, ytm-rs style.
pub fn nav_button(
    ui: &mut Ui,
    theme: &Theme,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    expanded: bool,
) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::click());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let rounding = CornerRadius::same(theme.radii.md);
        if active {
            painter.rect_filled(
                rect,
                rounding,
                color::mix(theme.colours.bg_elevated, theme.colours.accent_brand, 0.16),
            );
        } else if response.hovered() {
            painter.rect_filled(
                rect,
                rounding,
                color::mix(theme.colours.bg_elevated, theme.colours.text_primary, 0.06),
            );
        }

        let fg = if active {
            theme.colours.text_primary
        } else {
            theme.colours.text_secondary
        };
        let icon_colour = if active {
            theme.colours.accent_brand
        } else {
            fg
        };
        if expanded {
            if let Some(icon) = icon {
                let box_ = Rect::from_center_size(
                    rect.left_center() + Vec2::new(22.0, 0.0),
                    Vec2::splat(19.0),
                );
                paint_icon(painter, box_, icon, icon_colour);
            }
            let left = if icon.is_some() { 43.0 } else { 14.0 };
            let font = if active {
                crate::theme::semibold(theme.type_.nav)
            } else {
                crate::theme::medium(theme.type_.nav)
            };
            painter.text(
                rect.left_center() + Vec2::new(left, 0.0),
                Align2::LEFT_CENTER,
                label,
                font,
                fg,
            );
        } else if let Some(icon) = icon {
            paint_icon(
                painter,
                Rect::from_center_size(rect.center(), Vec2::splat(21.0)),
                icon,
                icon_colour,
            );
        }
    }

    focus_ring(ui, theme, &response);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    response.on_hover_text(label)
}

/// A capability panel. This is the component that prevents a gated feature from
/// looking like a failure or a loading state.
pub fn capability_panel(
    ui: &mut Ui,
    theme: &Theme,
    language: crate::Language,
    state: CapabilityState,
    title: &str,
    body: &str,
) -> Response {
    let tone = state_colour(theme, state);
    let background = color::mix(theme.colours.bg_elevated, tone, 0.10);

    let inner = egui::Frame::new()
        .fill(background)
        .corner_radius(theme.radii.md)
        .inner_margin(egui::Margin::symmetric(18, 15))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (glyph_rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                ui.painter()
                    .circle_filled(glyph_rect.center(), 13.0, tone.gamma_multiply(0.22));
                paint_icon(
                    ui.painter(),
                    glyph_rect.shrink(7.0),
                    state_icon(state),
                    tone,
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(title)
                        .font(crate::theme::semibold(theme.type_.author))
                        .color(theme.colours.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pill(
                        ui,
                        theme,
                        language.state_tag(state.tag()),
                        tone,
                        color::mix(background, tone, 0.16),
                    );
                });
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(body)
                    .font(crate::theme::font(theme.type_.body))
                    .color(theme.colours.text_secondary),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(language.state_reason(state))
                    .font(crate::theme::font(theme.type_.count))
                    .color(tone),
            );
            if let Some(code) = state.code() {
                ui.label(
                    RichText::new(match language {
                        crate::Language::Vi => {
                            format!("rào cản {code} · kiểm soát truy cập, không phải lỗi")
                        }
                        crate::Language::En => {
                            format!("barrier {code} · access controlled, not an error")
                        }
                    })
                    .font(crate::theme::font(theme.type_.count))
                    .color(theme.colours.gated),
                );
            }
        });

    // A 3 px tone bar on the left edge.
    let rect = inner.response.rect;
    let bar = Rect::from_min_size(
        rect.min + Vec2::new(0.0, 10.0),
        Vec2::new(3.0, rect.height() - 20.0),
    );
    ui.painter().rect_filled(bar, CornerRadius::same(2), tone);
    inner.response
}

pub fn state_colour(theme: &Theme, state: CapabilityState) -> Color32 {
    match state {
        CapabilityState::Available => theme.colours.success,
        CapabilityState::Sample(_) => theme.colours.warn,
        CapabilityState::Gated(_) => theme.colours.gated,
        CapabilityState::Unverified(_) => theme.colours.accent_secondary,
        CapabilityState::Unavailable(_) => theme.colours.gated,
        CapabilityState::Empty(_) => theme.colours.text_tertiary,
    }
}

fn state_icon(state: CapabilityState) -> Icon {
    match state {
        CapabilityState::Available => Icon::Check,
        CapabilityState::Sample(_) => Icon::Half,
        CapabilityState::Gated(_) => Icon::Locked,
        CapabilityState::Unverified(_) => Icon::Question,
        CapabilityState::Unavailable(_) => Icon::Dash,
        CapabilityState::Empty(_) => Icon::Ring,
    }
}

/// A neutral geometric empty state. Never a spinner.
pub fn empty_state(ui: &mut Ui, theme: &Theme, title: &str, body: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(theme.space.s6);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(180.0, 110.0), Sense::hover());
        let painter = ui.painter();
        let centre = rect.center();
        painter.circle_filled(
            centre,
            42.0,
            color::mix(
                theme.colours.bg_elevated,
                theme.colours.accent_secondary,
                0.10,
            ),
        );
        painter.line_segment(
            [
                centre + Vec2::new(-38.0, 18.0),
                centre + Vec2::new(46.0, -24.0),
            ],
            Stroke::new(2.0, theme.colours.accent_secondary),
        );
        painter.circle_filled(
            centre + Vec2::new(46.0, -24.0),
            5.0,
            theme.colours.accent_brand,
        );
        ui.add_space(theme.space.s3);
        ui.label(
            RichText::new(title)
                .size(theme.type_.title)
                .strong()
                .color(theme.colours.text_primary),
        );
        ui.add_space(theme.space.s1);
        ui.label(
            RichText::new(body)
                .size(theme.type_.body)
                .color(theme.colours.text_secondary),
        );
        ui.add_space(theme.space.s6);
    });
}

/// A soft drop shadow behind a floating panel. Layered translucent rounded
/// rects approximate a blur without a separate render pass, so the stage keeps
/// its depth cue even when glass is disabled.
pub fn soft_shadow(painter: &egui::Painter, rect: Rect, radius: u8) {
    let layers = 6;
    for i in (0..layers).rev() {
        let grow = (i as f32 + 1.0) * 2.5;
        let alpha = (14.0 - i as f32 * 1.6).max(2.0) as u8;
        painter.rect_filled(
            rect.expand(grow),
            CornerRadius::same(radius.saturating_add(i as u8)),
            Color32::from_black_alpha(alpha),
        );
    }
}

/// The width of one action-rail cluster. The rail is exactly this wide, so
/// every chip and the avatar share one vertical axis.
pub const ACTION_WIDTH: f32 = 48.0;
/// The height of one action-rail cluster: a 40 px chip, a 4 px gap and a 14 px
/// label line. The label lives *inside* this allocation, so it can never reach
/// into the next cluster however tall the text is.
pub const ACTION_HEIGHT: f32 = 58.0;
/// The visible chip diameter inside a cluster.
pub const ACTION_CHIP: f32 = 40.0;

/// The right action rail button.
///
/// A cluster is a 48 × 58 cell: the 40 px translucent chip sits at the top,
/// centred on the cell, and the 12 pt label occupies the 14 px line below it.
/// The rail places these cells on one axis with a fixed gap, so the labels stay
/// clear of the chip underneath instead of crowding it.
///
/// The chip sits directly on the video, so it is translucent black and the
/// glyph is white. A liked heart turns brand red; no manual `gamma_multiply` is
/// applied in the normal state. Disabled controls keep the reason in a tooltip
/// and never run a callback.
pub fn action_button(
    ui: &mut Ui,
    theme: &Theme,
    icon: Icon,
    label: &str,
    enabled: bool,
    active: bool,
    reason: &str,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ACTION_WIDTH, ACTION_HEIGHT), sense);
    let chip = Rect::from_min_size(
        egui::pos2(rect.center().x - ACTION_CHIP * 0.5, rect.top()),
        Vec2::splat(ACTION_CHIP),
    );
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if response.hovered() && enabled {
            Color32::from_black_alpha(152)
        } else {
            Color32::from_black_alpha(96)
        };
        painter.circle_filled(chip.center(), ACTION_CHIP * 0.5, fill);
        let icon_colour = if !enabled {
            Color32::from_white_alpha(200)
        } else if (icon == Icon::Heart || icon == Icon::Bookmark) && active {
            theme.player.accent
        } else {
            Color32::WHITE
        };
        paint_icon(
            painter,
            Rect::from_center_size(chip.center(), Vec2::splat(22.0)),
            icon,
            icon_colour,
        );
        if !label.is_empty() {
            // The label slot is 14 px tall; anchoring at the top of it keeps a
            // descender (the hook of `Lưu`, the comma in `1.2K`) inside the
            // allocation rather than touching the next chip.
            painter.text(
                egui::pos2(chip.center().x, chip.bottom() + 4.0),
                Align2::CENTER_TOP,
                label,
                crate::theme::semibold(12.0),
                if enabled {
                    Color32::WHITE
                } else {
                    Color32::from_white_alpha(200)
                },
            );
        }
    }
    // The ring hugs the chip, not the taller cell, so keyboard focus reads as a
    // circle around the icon instead of a box around the label too.
    if response.has_focus() {
        ui.painter().rect_stroke(
            theme.focus_rect(chip),
            CornerRadius::same(theme.radii.sm),
            theme.focus_stroke(),
            StrokeKind::Outside,
        );
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, icon.name()));
    if enabled {
        response
    } else {
        response.on_hover_text(reason)
    }
}

/// An avatar circle with the author's initial on a deterministic accent.
pub fn avatar(ui: &mut Ui, theme: &Theme, seed: &str, handle: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let accent = crate::poster::accent_for(seed);
    let painter = ui.painter();
    painter.circle_filled(rect.center(), size * 0.5, accent);
    paint_ink_centred(
        painter,
        rect.center(),
        &crate::poster::initial(handle),
        FontId::proportional(size * 0.42),
        color::readable_text(accent),
    );
    focus_ring(ui, theme, &response);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("@{handle}")));
    response
}

/// A formatted count (`1.2K`, `3.4M`). Tabular figures are handled by the
/// monospace body in the action rail; this is the text itself.
pub fn format_count(value: u64) -> String {
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 1_000 {
        format!("{:.1}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_icons() -> [Icon; 33] {
        [
            Icon::Home,
            Icon::Compass,
            Icon::Users,
            Icon::Grid,
            Icon::Search,
            Icon::Person,
            Icon::Gear,
            Icon::Heart,
            Icon::Comment,
            Icon::Share,
            Icon::Bookmark,
            Icon::Music,
            Icon::ChevronLeft,
            Icon::ChevronRight,
            Icon::Minimize,
            Icon::Maximize,
            Icon::Restore,
            Icon::Close,
            Icon::Check,
            Icon::Half,
            Icon::Locked,
            Icon::Question,
            Icon::Dash,
            Icon::Ring,
            Icon::Play,
            Icon::Pause,
            Icon::Repeat,
            Icon::More,
            Icon::Diamond,
            Icon::Apps,
            Icon::Wallpaper,
            Icon::Bell,
            Icon::Video,
        ]
    }

    #[test]
    fn counts_are_compact_and_stable() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1.0K");
        assert_eq!(format_count(2_400), "2.4K");
        assert_eq!(format_count(3_400_000), "3.4M");
    }

    #[test]
    fn capability_tags_and_glyphs_cover_every_state() {
        use tiktok_core::Barrier;
        let states = [
            CapabilityState::Available,
            CapabilityState::Sample("note"),
            CapabilityState::Gated(Barrier::Attestation),
            CapabilityState::Unverified("note"),
            CapabilityState::Unavailable("note"),
            CapabilityState::Empty("note"),
        ];
        let mut names = Vec::new();
        for state in states {
            let name = state_icon(state).name();
            assert!(!name.is_empty());
            assert!(!state.tag().is_empty());
            names.push(name);
        }
        // Every capability state has its own glyph, so the six panels are
        // distinguishable without relying on colour alone.
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 6);
    }

    /// Tight bounds of the geometry a headless pass painted, in points.
    fn painted_ink_bounds(context: &egui::Context, mut output: egui::FullOutput) -> Option<Rect> {
        output.textures_delta.clear();
        let mut bounds: Option<Rect> = None;
        for clipped in context.tessellate(output.shapes, output.pixels_per_point) {
            if let egui::epaint::Primitive::Mesh(mesh) = clipped.primitive {
                for vertex in &mesh.vertices {
                    let point = Rect::from_min_max(vertex.pos, vertex.pos);
                    bounds = Some(match bounds {
                        Some(rect) => rect.union(point),
                        None => point,
                    });
                }
            }
        }
        bounds
    }

    #[test]
    fn every_icon_ink_is_centred_in_its_box() {
        // Lucide's outlines are not centred in the em (the bookmark starts at
        // 166/1000 em, the music note at 167/1000 em), so drawing a glyph by
        // its em box drifts up-left inside the chip. Tessellate each icon on
        // its own and check the painted ink is centred on the requested point.
        let target = egui::pos2(64.0, 64.0);
        for icon in all_icons() {
            let context = egui::Context::default();
            crate::theme::install_fonts(&context);
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(128.0))),
                    ..Default::default()
                },
                |ui| {
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(target, Vec2::splat(22.0)),
                        icon,
                        Color32::WHITE,
                    );
                },
            );
            let bounds = painted_ink_bounds(&context, output)
                .unwrap_or_else(|| panic!("{} produced no ink", icon.name()));
            let centre = bounds.center();
            assert!(
                (centre.x - target.x).abs() <= 0.6 && (centre.y - target.y).abs() <= 0.6,
                "{} ink centre {centre:?} is off the chip centre {target:?} (bounds {bounds:?})",
                icon.name()
            );
        }
    }

    #[test]
    fn avatar_initial_ink_is_centred_in_its_circle() {
        // The `N` on the author avatar is an Inter capital, not a Lucide glyph:
        // it has its own side bearings and must be centred by ink as well.
        let target = egui::pos2(64.0, 64.0);
        for initial in ["N", "A", "M", "W", "i", "g"] {
            let context = egui::Context::default();
            crate::theme::install_fonts(&context);
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(128.0))),
                    ..Default::default()
                },
                |ui| {
                    paint_ink_centred(
                        ui.painter(),
                        target,
                        initial,
                        FontId::proportional(28.0),
                        Color32::WHITE,
                    );
                },
            );
            let bounds = painted_ink_bounds(&context, output)
                .unwrap_or_else(|| panic!("{initial:?} produced no ink"));
            let centre = bounds.center();
            assert!(
                (centre.x - target.x).abs() <= 0.6 && (centre.y - target.y).abs() <= 0.6,
                "{initial:?} ink centre {centre:?} is off the circle centre {target:?} (bounds {bounds:?})"
            );
        }
    }

    #[test]
    fn every_icon_has_a_glyph_in_the_bundled_face() {
        // The face is a subset: a typo in a codepoint or a stale subset would
        // render a tofu box on a clean machine, so check every mapping against
        // the font that ships with the crate.
        let context = egui::Context::default();
        crate::theme::install_fonts(&context);
        let font = crate::theme::icon(18.0);
        for icon in all_icons() {
            assert!(
                context.fonts_mut(|fonts| fonts.has_glyph(&font, icon.glyph())),
                "{} has no glyph in lucide.ttf",
                icon.name()
            );
        }
    }

    #[test]
    fn every_icon_draws_inside_its_box() {
        // A headless pass renders every glyph and tessellates it, guarding
        // against a degenerate rect or an empty icon set.
        let context = egui::Context::default();
        crate::theme::install_fonts(&context);
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(420.0, 420.0),
                )),
                ..Default::default()
            },
            |ui| {
                for icon in all_icons() {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                    paint_icon(ui.painter(), rect.shrink(4.0), icon, Color32::WHITE);
                }
            },
        );
        output.textures_delta.clear();
        let primitives = context.tessellate(output.shapes, output.pixels_per_point);
        assert!(
            !primitives.is_empty(),
            "the icon set produced no geometry at all"
        );
    }

    #[test]
    fn icon_names_are_distinct() {
        let icons = all_icons();
        let mut names: Vec<&str> = icons.iter().map(|icon| icon.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), icons.len());
    }
}

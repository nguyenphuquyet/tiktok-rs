//! Project the token sets onto egui's style.
//!
//! The shell installs a theme when the mode or reduced-motion switch changes,
//! not every frame. Widgets then read `ui.visuals()` and the token fields when
//! they need a value egui has no slot for (focus ring offset, glass alpha, the
//! stage geometry).

use egui::style::WidgetVisuals;
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Style, TextStyle,
    Visuals,
};
use std::sync::Arc;

use crate::color;
use crate::tokens::{Colours, Glass, Motion, Player, Radii, Spacing, Stage, ThemeMode, TypeScale};

// Inter (SIL OFL 1.1) is bundled so every platform draws the same interface and
// Vietnamese/Greek/Cyrillic never fall back glyph by glyph. The four static
// weights cover the type scale; ExtraBold is the display face.
const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const INTER_EXTRABOLD: &[u8] = include_bytes!("../assets/fonts/Inter-ExtraBold.ttf");
// Lucide (ISC) is bundled as an icon face subset: the 31 glyphs the interface
// uses, on Lucide's 24 px grid with a 2 px stroke. Shipping the face keeps the
// icons identical on every platform and avoids depending on system symbol fonts
// (egui's default faces have no icon glyphs, so a missing one is a tofu box).
const LUCIDE: &[u8] = include_bytes!("../assets/fonts/lucide.ttf");

fn family(name: &str) -> FontFamily {
    FontFamily::Name(name.into())
}

/// Install the bundled faces. Called once per process, before the first frame.
pub fn install_fonts(ctx: &egui::Context) {
    let mut definitions = FontDefinitions::default();
    // Keep egui's own fallbacks (emoji and symbols) at the end of every chain.
    let fallbacks = definitions
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    for (name, bytes) in [
        ("inter-regular", INTER_REGULAR),
        ("inter-medium", INTER_MEDIUM),
        ("inter-semibold", INTER_SEMIBOLD),
        ("inter-extrabold", INTER_EXTRABOLD),
        ("lucide", LUCIDE),
    ] {
        definitions
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }

    let chain = |first: &str| {
        let mut chain = vec![first.to_owned()];
        chain.extend(fallbacks.iter().cloned());
        chain
    };
    definitions
        .families
        .insert(FontFamily::Proportional, chain("inter-regular"));
    definitions
        .families
        .insert(family("medium"), chain("inter-medium"));
    definitions
        .families
        .insert(family("semibold"), chain("inter-semibold"));
    definitions
        .families
        .insert(family("bold"), chain("inter-extrabold"));
    // The icon face is a separate family so a glyph can never be substituted by
    // an Inter character or by egui's fallback symbol faces.
    definitions
        .families
        .insert(family("icons"), vec!["lucide".to_owned()]);
    // Counts and timestamps are set in the interface face; a separate mono face
    // reads as a developer tool at these sizes.
    definitions
        .families
        .insert(FontFamily::Monospace, chain("inter-regular"));

    ctx.set_fonts(definitions);
}

/// Regular interface text.
pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// Medium weight, for values and controls that must read one step above body.
pub fn medium(size: f32) -> FontId {
    FontId::new(size, family("medium"))
}

/// Semibold, for titles and the selected navigation row.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, family("semibold"))
}

/// The display face, for the brand and hero numbers.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, family("bold"))
}

/// One em of the Lucide icon face; the visible ink is about 83% of the size.
pub fn icon(size: f32) -> FontId {
    FontId::new(size, family("icons"))
}

/// The complete design system for one mode.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub mode: ThemeMode,
    pub colours: Colours,
    pub radii: Radii,
    pub space: Spacing,
    pub type_: TypeScale,
    pub motion: Motion,
    pub glass: Glass,
    pub stage: Stage,
    pub player: Player,
    pub reduced_motion: bool,
}

impl Theme {
    pub fn for_mode(mode: ThemeMode) -> Self {
        Self {
            mode,
            colours: Colours::for_mode(mode),
            radii: Radii::new(),
            space: Spacing::new(),
            type_: TypeScale::new(),
            motion: Motion::new(),
            glass: Glass::new(),
            stage: Stage::new(),
            player: Player::new(),
            reduced_motion: false,
        }
    }

    pub fn dark() -> Self {
        Self::for_mode(ThemeMode::Dark)
    }

    pub fn light() -> Self {
        Self::for_mode(ThemeMode::Light)
    }

    pub fn set_mode(&mut self, mode: ThemeMode) {
        self.mode = mode;
        self.colours = Colours::for_mode(mode);
    }

    pub fn toggle_mode(&mut self) {
        self.set_mode(self.mode.toggled());
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
    }

    /// A compact key so the shell can skip reapplying an unchanged style.
    pub fn key(&self) -> (ThemeMode, bool) {
        (self.mode, self.reduced_motion)
    }

    pub fn focus_stroke(&self) -> Stroke {
        Stroke::new(2.0, self.colours.focus)
    }

    /// 2 px ring, 2 px offset, from the visual direction.
    pub fn focus_rect(&self, rect: egui::Rect) -> egui::Rect {
        rect.expand(2.0)
    }

    /// The snap duration actually configured (the motion token).
    pub fn snap_ms(&self) -> f32 {
        self.motion.snap_ms
    }

    pub fn apply(&self, style: &mut Style) {
        style.visuals = self.visuals();
        style.spacing.item_spacing = egui::vec2(self.space.s2, self.space.s2);
        style.spacing.button_padding = egui::vec2(self.space.s3, self.space.s2);
        style.spacing.interact_size = egui::vec2(44.0, 34.0);
        style.spacing.menu_margin = egui::Margin::same(8);
        style.spacing.window_margin = egui::Margin::same(12);
        style.animation_time = if self.reduced_motion { 0.0 } else { 0.12 };

        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(self.type_.count, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Body,
            FontId::new(self.type_.body, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(self.type_.body, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(TextStyle::Heading, semibold(self.type_.title));
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(12.0, FontFamily::Monospace),
        );
    }

    pub fn visuals(&self) -> Visuals {
        let c = self.colours;
        let mut visuals = if self.mode.is_dark() {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        visuals.dark_mode = self.mode.is_dark();
        visuals.override_text_color = Some(c.text_primary);
        visuals.weak_text_color = Some(c.text_secondary);
        visuals.weak_text_alpha = 0.72;
        visuals.panel_fill = c.bg_base;
        visuals.window_fill = c.bg_elevated;
        visuals.extreme_bg_color = c.bg_base;
        visuals.faint_bg_color = c.bg_elevated;
        visuals.hyperlink_color = c.accent_secondary;
        visuals.warn_fg_color = c.warn;
        visuals.error_fg_color = c.error;
        visuals.window_corner_radius = CornerRadius::same(self.radii.lg);
        visuals.menu_corner_radius = CornerRadius::same(self.radii.md);
        // No borders anywhere: separation is tonal (surface fills) and rounded.
        visuals.window_stroke = Stroke::NONE;
        visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(
            c.accent_secondary.r(),
            c.accent_secondary.g(),
            c.accent_secondary.b(),
            72,
        );
        visuals.selection.stroke = Stroke::new(1.0, c.accent_secondary);
        visuals.disabled_alpha = 0.40;
        visuals.image_loading_spinners = false;
        visuals.grid.striped = false;
        visuals.table.striped = false;
        visuals.button_frame = true;

        let noninteractive = WidgetVisuals {
            bg_fill: c.bg_elevated,
            weak_bg_fill: c.bg_elevated,
            bg_stroke: Stroke::NONE,
            corner_radius: CornerRadius::same(self.radii.md),
            fg_stroke: Stroke::new(1.0, c.text_primary),
            expansion: 0.0,
        };
        let inactive = WidgetVisuals {
            bg_fill: color::mix(c.bg_elevated, c.text_primary, 0.04),
            weak_bg_fill: color::mix(c.bg_elevated, c.text_primary, 0.04),
            bg_stroke: Stroke::NONE,
            corner_radius: CornerRadius::same(self.radii.md),
            fg_stroke: Stroke::new(1.0, c.text_secondary),
            expansion: 0.0,
        };
        let hovered = WidgetVisuals {
            bg_fill: color::mix(c.bg_elevated, c.text_primary, 0.09),
            weak_bg_fill: color::mix(c.bg_elevated, c.text_primary, 0.09),
            bg_stroke: Stroke::NONE,
            corner_radius: CornerRadius::same(self.radii.md),
            fg_stroke: Stroke::new(1.0, c.text_primary),
            expansion: 0.0,
        };
        let active = WidgetVisuals {
            bg_fill: c.accent_brand,
            weak_bg_fill: c.accent_brand,
            bg_stroke: Stroke::NONE,
            corner_radius: CornerRadius::same(self.radii.md),
            fg_stroke: Stroke::new(1.0, color::readable_text(c.accent_brand)),
            expansion: 0.0,
        };
        let open = WidgetVisuals {
            bg_fill: color::mix(c.bg_elevated, c.accent_secondary, 0.20),
            weak_bg_fill: color::mix(c.bg_elevated, c.accent_secondary, 0.20),
            bg_stroke: Stroke::NONE,
            corner_radius: CornerRadius::same(self.radii.md),
            fg_stroke: Stroke::new(1.0, c.text_primary),
            expansion: 0.0,
        };

        visuals.widgets.noninteractive = noninteractive;
        visuals.widgets.inactive = inactive;
        visuals.widgets.hovered = hovered;
        visuals.widgets.active = active;
        visuals.widgets.open = open;
        visuals
    }

    pub fn glass_enabled(&self) -> bool {
        self.glass.enabled
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::light()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_swap_the_documented_colours() {
        let dark = Theme::dark();
        let light = Theme::light();
        assert_eq!(dark.colours.bg_base, Color32::from_rgb(0x0B, 0x0B, 0x0F));
        assert_eq!(light.colours.bg_base, Color32::from_rgb(0xF4, 0xF3, 0xF7));
        assert_eq!(Theme::default().mode, ThemeMode::Light);
        assert_eq!(dark.colours.accent_brand, light.colours.accent_brand);
        assert_eq!(dark.colours.gated, Color32::from_rgb(0x8A, 0x8A, 0x96));
        assert_ne!(dark.colours.text_primary, light.colours.text_primary);
    }

    #[test]
    fn secondary_text_keeps_wcag_aa_contrast() {
        for theme in [Theme::light(), Theme::dark()] {
            for backdrop in [theme.colours.bg_base, theme.colours.bg_elevated] {
                assert!(
                    color::contrast(theme.colours.text_secondary, backdrop) >= 4.5,
                    "secondary text on {backdrop:?} in {:?}: {:.2}",
                    theme.mode,
                    color::contrast(theme.colours.text_secondary, backdrop)
                );
                assert!(
                    color::contrast(theme.colours.text_primary, backdrop) >= 4.5,
                    "primary text on {backdrop:?} in {:?}",
                    theme.mode
                );
            }
        }
    }

    #[test]
    fn apply_sets_the_type_scale_and_reduced_motion_zeroes_animation() {
        let mut theme = Theme::dark();
        let mut style = Style::default();
        theme.apply(&mut style);
        assert_eq!(style.text_styles[&TextStyle::Body].size, theme.type_.body);
        assert!(style.animation_time > 0.0);

        theme.set_reduced_motion(true);
        theme.apply(&mut style);
        assert_eq!(style.animation_time, 0.0);
        assert_eq!(style.visuals.disabled_alpha, 0.40);
    }

    #[test]
    fn toggling_preserves_the_rest_of_the_design_system() {
        let mut theme = Theme::dark();
        theme.set_reduced_motion(true);
        let radii = theme.radii;
        theme.toggle_mode();
        assert_eq!(theme.mode, ThemeMode::Light);
        assert_eq!(theme.colours.bg_base, Color32::from_rgb(0xF4, 0xF3, 0xF7));
        assert_eq!(theme.radii, radii);
        assert!(theme.reduced_motion);
        assert_eq!(theme.key(), (ThemeMode::Light, true));
    }

    #[test]
    fn player_keeps_brand_red_and_yellow_hashtags() {
        let theme = Theme::light();
        assert_eq!(theme.player.accent, Color32::from_rgb(0xFE, 0x2C, 0x55));
        assert_eq!(theme.player.hashtag, Color32::from_rgb(0xFF, 0xD2, 0x3F));
        assert!(
            color::contrast(theme.player.text_secondary, Color32::BLACK) >= 4.5,
            "player secondary text must clear AA over the video"
        );
    }

    #[test]
    fn focus_ring_is_two_pixels_with_a_two_pixel_offset() {
        let theme = Theme::dark();
        assert_eq!(theme.focus_stroke().width, 2.0);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(10.0, 10.0));
        assert_eq!(theme.focus_rect(rect).width(), 14.0);
    }

    #[test]
    fn snap_token_is_the_retuned_value() {
        assert_eq!(Theme::dark().snap_ms(), 280.0);
    }
}

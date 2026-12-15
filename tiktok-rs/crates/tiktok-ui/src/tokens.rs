//! Design tokens for the native client.
//!
//! The values are ours. Two rules from `research/UI_VISUAL_DIRECTION.md` are
//! baked in here rather than left to call sites:
//!
//! * light is the default, and dark is a first-class set, not an afterthought;
//! * access-controlled (`gated`) is grey. It is a normal state, never an error.
//!
//! Separation is tonal and rounded: there are no hairline borders anywhere in
//! the system. Surfaces, spacing and corner radii carry the hierarchy.
//!
//! Nothing in this module knows about egui's style; [`crate::theme::Theme`]
//! projects these tokens onto a [`egui::Style`].

use egui::Color32;

/// Which token set is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    Dark,
    /// The default. Light is the shipping look; dark is the alternate set.
    #[default]
    Light,
}

impl ThemeMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn is_dark(self) -> bool {
        self == Self::Dark
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }
}

/// Colour tokens. Hex values are documented in the visual direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colours {
    pub bg_base: Color32,
    pub bg_elevated: Color32,
    pub bg_overlay: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_tertiary: Color32,
    pub accent_brand: Color32,
    pub accent_secondary: Color32,
    pub success: Color32,
    pub warn: Color32,
    pub gated: Color32,
    pub error: Color32,
    pub focus: Color32,
}

impl Colours {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    /// `bg/base #0B0B0F`, `accent/brand #FE2C55`, `accent/secondary #25F4EE`.
    pub fn dark() -> Self {
        Self {
            bg_base: Color32::from_rgb(0x0B, 0x0B, 0x0F),
            bg_elevated: Color32::from_rgb(0x16, 0x16, 0x1C),
            bg_overlay: Color32::from_rgba_premultiplied(0, 0, 0, 140),
            text_primary: Color32::from_rgba_premultiplied(255, 255, 255, 235),
            text_secondary: Color32::from_rgba_premultiplied(255, 255, 255, 184),
            text_tertiary: Color32::from_rgba_premultiplied(255, 255, 255, 128),
            accent_brand: Color32::from_rgb(0xFE, 0x2C, 0x55),
            accent_secondary: Color32::from_rgb(0x25, 0xF4, 0xEE),
            success: Color32::from_rgb(0x2B, 0xD9, 0x7C),
            warn: Color32::from_rgb(0xF2, 0xA3, 0x3A),
            gated: Color32::from_rgb(0x8A, 0x8A, 0x96),
            error: Color32::from_rgb(0xFF, 0x5A, 0x5A),
            focus: Color32::from_rgb(0x25, 0xF4, 0xEE),
        }
    }

    /// `bg/base #F4F3F7`, `bg/elevated #FFFFFF`, `accent/secondary #0FB8B2`.
    pub fn light() -> Self {
        Self {
            bg_base: Color32::from_rgb(0xF4, 0xF3, 0xF7),
            bg_elevated: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            bg_overlay: Color32::from_rgba_premultiplied(0, 0, 0, 90),
            text_primary: Color32::from_rgb(0x16, 0x16, 0x1C),
            text_secondary: Color32::from_rgb(0x4A, 0x47, 0x52),
            text_tertiary: Color32::from_rgb(0x6B, 0x67, 0x73),
            accent_brand: Color32::from_rgb(0xFE, 0x2C, 0x55),
            accent_secondary: Color32::from_rgb(0x0F, 0xB8, 0xB2),
            success: Color32::from_rgb(0x12, 0x9A, 0x55),
            warn: Color32::from_rgb(0xA9, 0x64, 0x00),
            gated: Color32::from_rgb(0x6E, 0x6A, 0x78),
            error: Color32::from_rgb(0xC6, 0x2F, 0x3A),
            focus: Color32::from_rgb(0x0F, 0xB8, 0xB2),
        }
    }
}

/// The video player's fixed palette.
///
/// The viewport behind the phone keeps the extracted ambient tint; these are
/// the colours that sit on the video itself. Hashtags are yellow and the accent
/// is brand red in both themes, so caption copy keeps its contrast over the dark
/// bottom gradient. Secondary copy is a light grey that clears WCAG AA over
/// black.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Player {
    pub accent: Color32,
    pub hashtag: Color32,
    pub text_secondary: Color32,
}

impl Player {
    pub const fn new() -> Self {
        Self {
            // `accent/brand #FE2C55`.
            accent: Color32::from_rgb(0xFE, 0x2C, 0x55),
            // `hashtag #FFD23F`.
            hashtag: Color32::from_rgb(0xFF, 0xD2, 0x3F),
            // 9.6:1 on black; kept for music, author name and metadata.
            text_secondary: Color32::from_rgb(0xD2, 0xD2, 0xD8),
        }
    }
}

impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}

/// Corner radii, in points. `full` is a pill.
///
/// The scale follows the ytm-rs house style we adapted: controls and rows sit
/// around 10–14 px, cards and the stage around 20 px, chips are full pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Radii {
    pub sm: u8,
    pub md: u8,
    pub lg: u8,
    pub full: u8,
}

impl Radii {
    pub const fn new() -> Self {
        Self {
            sm: 10,
            md: 14,
            lg: 22,
            full: 255,
        }
    }
}

impl Default for Radii {
    fn default() -> Self {
        Self::new()
    }
}

/// Spacing scale from the visual direction (`space/1` … `space/6`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spacing {
    pub s1: f32,
    pub s2: f32,
    pub s3: f32,
    pub s4: f32,
    pub s6: f32,
}

impl Spacing {
    pub const fn new() -> Self {
        Self {
            s1: 4.0,
            s2: 8.0,
            s3: 12.0,
            s4: 16.0,
            s6: 24.0,
        }
    }
}

impl Default for Spacing {
    fn default() -> Self {
        Self::new()
    }
}

/// Type scale, in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypeScale {
    pub caption: f32,
    pub author: f32,
    pub count: f32,
    pub nav: f32,
    pub section: f32,
    pub body: f32,
    pub title: f32,
    pub hero: f32,
}

impl TypeScale {
    pub const fn new() -> Self {
        Self {
            caption: 15.0,
            author: 16.0,
            count: 12.0,
            nav: 16.0,
            section: 18.0,
            body: 14.0,
            title: 20.0,
            hero: 28.0,
        }
    }
}

impl Default for TypeScale {
    fn default() -> Self {
        Self::new()
    }
}

/// Motion durations, in milliseconds. `snap_ms` is the retuned pager target
/// (Spike 3 measured 775 ms with the old spring; the table asks for 280 ms).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub hover_ms: f32,
    pub menu_ms: f32,
    pub drawer_ms: f32,
    pub snap_ms: f32,
    pub route_ms: f32,
    pub ambient_ms: f32,
}

impl Motion {
    pub const fn new() -> Self {
        Self {
            hover_ms: 120.0,
            menu_ms: 160.0,
            drawer_ms: 220.0,
            snap_ms: 280.0,
            route_ms: 180.0,
            ambient_ms: 600.0,
        }
    }
}

impl Default for Motion {
    fn default() -> Self {
        Self::new()
    }
}

/// Glass budget. The hard cap is four panels per frame; the fifth panel and any
/// panel after it fall back to an opaque tint. Spike 4 measured 8.29 ms for one
/// 1080×600 panel and 16.69 ms for eight, so four is the last safe count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    pub enabled: bool,
    pub max_panels: usize,
    /// Downsample factor before the blur. Spike 4 used 4×.
    pub downsample: usize,
    /// Box-blur passes at the downsampled size. Spike 4 used 3.
    pub passes: usize,
    /// Blur radius at the downsampled size.
    pub radius: usize,
    /// Tint alpha over the blurred backdrop.
    pub tint_alpha: u8,
    /// Alpha of the solid fallback.
    pub fallback_alpha: u8,
}

impl Glass {
    pub const fn new() -> Self {
        Self {
            enabled: true,
            max_panels: 4,
            downsample: 4,
            passes: 3,
            radius: 8,
            tint_alpha: 196,
            fallback_alpha: 244,
        }
    }
}

impl Default for Glass {
    fn default() -> Self {
        Self::new()
    }
}

/// Stage geometry. The stage is the only place a video is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stage {
    pub max_width: f32,
    pub gutter: f32,
    pub caption_max_lines: usize,
    pub safe_bottom: f32,
    pub safe_right: f32,
    pub action_rail: f32,
}

impl Stage {
    pub const fn new() -> Self {
        Self {
            max_width: 720.0,
            gutter: 24.0,
            caption_max_lines: 3,
            safe_bottom: 0.12,
            safe_right: 0.15,
            action_rail: 48.0,
        }
    }
}

impl Default for Stage {
    fn default() -> Self {
        Self::new()
    }
}

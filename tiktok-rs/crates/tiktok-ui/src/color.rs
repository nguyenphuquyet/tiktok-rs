//! Dominant-colour extraction and the ambient tint transition.
//!
//! The extracted accent is never used raw. It is mixed 60 % with the frame and
//! 40 % with `accent/brand`, then its luma is clamped to 90–200 so a bright
//! yellow frame cannot turn the heart into an unreadable blob. The tint that
//! drives the stage background moves linearly over 600 ms.

use egui::Color32;

use crate::tokens::Colours;

/// Rec. 709 luma, rounded to 0–255.
pub fn luma(color: Color32) -> u8 {
    let r = f32::from(color.r());
    let g = f32::from(color.g());
    let b = f32::from(color.b());
    (0.2126 * r + 0.7152 * g + 0.0722 * b)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// Linear interpolation from `from` to `to`. `t` is clamped to 0–1.
pub fn mix(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        channel(from.r(), to.r()),
        channel(from.g(), to.g()),
        channel(from.b(), to.b()),
        channel(from.a(), to.a()),
    )
}

/// Keep a colour's perceived brightness inside `[min, max]` by blending it
/// toward white or black. Hue is preserved; only brightness moves.
pub fn clamp_luma(color: Color32, min: u8, max: u8) -> Color32 {
    let l = luma(color);
    if l < min {
        let headroom = 255 - l;
        let t = if headroom == 0 {
            0.0
        } else {
            f32::from(min - l) / f32::from(headroom)
        };
        mix(color, Color32::WHITE, t)
    } else if l > max {
        let t = f32::from(l - max) / f32::from(l.max(1));
        mix(color, Color32::BLACK, t)
    } else {
        color
    }
}

/// Composite a premultiplied-`Color32` foreground over an opaque backdrop.
pub fn composite(fg: Color32, bg: Color32) -> Color32 {
    let a = f32::from(fg.a()) / 255.0;
    let channel = |src: u8, dst: u8| {
        (f32::from(src) + f32::from(dst) * (1.0 - a))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(
        channel(fg.r(), bg.r()),
        channel(fg.g(), bg.g()),
        channel(fg.b(), bg.b()),
    )
}

/// WCAG relative luminance for a colour.
pub fn relative_luminance(color: Color32) -> f32 {
    fn linear(value: u8) -> f32 {
        let s = f32::from(value) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

/// WCAG contrast ratio of text over its actual backdrop (1.0–21.0).
pub fn contrast(text: Color32, backdrop: Color32) -> f32 {
    let foreground = relative_luminance(composite(text, backdrop));
    let background = relative_luminance(composite(backdrop, backdrop));
    let (lighter, darker) = if foreground >= background {
        (foreground, background)
    } else {
        (background, foreground)
    };
    (lighter + 0.05) / (darker + 0.05)
}

/// The readable-text colour for a background, preserving the 4.5:1 intent.
pub fn readable_text(background: Color32) -> Color32 {
    if luma(background) > 150 {
        Color32::from_rgb(0x16, 0x16, 0x1C)
    } else {
        Color32::from_rgba_premultiplied(255, 255, 255, 240)
    }
}

/// Weighted dominant colour of an RGBA buffer.
///
/// Saturated pixels win over near-grey ones, and near-black/near-white pixels
/// count for little because they are usually letterboxing or UI chrome. The
/// result is quantised to a 4-bit-per-channel histogram before averaging so one
/// noisy region cannot outvote a large coherent one.
pub fn dominant_rgba(rgba: &[u8], width: usize, height: usize) -> Option<Color32> {
    if width == 0 || height == 0 {
        return None;
    }
    let pixels = width.checked_mul(height)?;
    let have = rgba.len() / 4;
    if have < pixels {
        return None;
    }

    let stride = ((pixels / 24_000).max(1) as f64).sqrt().round() as usize;
    let stride = stride.max(1);

    let mut score = [0.0_f32; 4096];
    let mut sum = [[0.0_f32; 3]; 4096];
    let mut weight_total = 0.0_f32;

    let mut y = 0;
    while y < height {
        let mut x = 0;
        while x < width {
            let index = (y * width + x) * 4;
            if index + 3 >= rgba.len() {
                break;
            }
            let r = rgba[index];
            let g = rgba[index + 1];
            let b = rgba[index + 2];
            let a = rgba[index + 3];
            if a < 16 {
                x += stride;
                continue;
            }
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let saturation = f32::from(max - min) / 255.0;
            let l = (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0;
            // Ignore flattened black bars and blown highlights.
            let presence = if !(0.04..=0.97).contains(&l) {
                0.15
            } else {
                1.0
            };
            let weight = (0.25 + saturation * 2.0) * presence * (f32::from(a) / 255.0);
            let key = (usize::from(r >> 4) << 8) | (usize::from(g >> 4) << 4) | usize::from(b >> 4);
            score[key] += weight;
            sum[key][0] += f32::from(r) * weight;
            sum[key][1] += f32::from(g) * weight;
            sum[key][2] += f32::from(b) * weight;
            weight_total += weight;
            x += stride;
        }
        y += stride;
    }

    if weight_total <= f32::EPSILON {
        return None;
    }

    let mut best = 0;
    for key in 1..4096 {
        if score[key] > score[best] {
            best = key;
        }
    }
    let total = score[best];
    if total <= f32::EPSILON {
        return None;
    }
    let r = (sum[best][0] / total).round().clamp(0.0, 255.0) as u8;
    let g = (sum[best][1] / total).round().clamp(0.0, 255.0) as u8;
    let b = (sum[best][2] / total).round().clamp(0.0, 255.0) as u8;
    Some(Color32::from_rgb(r, g, b))
}

/// Turn a frame's dominant colour into the usable accent.
///
/// 60 % extracted + 40 % brand, then luma clamped to 90–200.
pub fn accent_from_rgba(rgba: &[u8], width: usize, height: usize, brand: Color32) -> Color32 {
    let extracted = dominant_rgba(rgba, width, height).unwrap_or(brand);
    let mixed = mix(brand, extracted, 0.60);
    clamp_luma(mixed, 90, 200)
}

/// The default accent when no frame has been seen yet.
pub fn default_accent(colours: &Colours) -> Color32 {
    clamp_luma(colours.accent_brand, 90, 200)
}

/// A 600 ms linear transition between ambient tints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TintTransition {
    from: Color32,
    to: Color32,
    started_ms: f64,
    duration_ms: f32,
}

impl TintTransition {
    pub fn new(initial: Color32, duration_ms: f32) -> Self {
        Self {
            from: initial,
            to: initial,
            started_ms: 0.0,
            duration_ms: duration_ms.max(1.0),
        }
    }

    pub fn target(&self) -> Color32 {
        self.to
    }

    pub fn from(&self) -> Color32 {
        self.from
    }

    /// Start moving toward `to`. Re-targeting from the current sample avoids a
    /// visible jump when the user scrolls faster than 600 ms.
    pub fn retarget(&mut self, to: Color32, now_ms: f64) {
        if to == self.to {
            return;
        }
        self.from = self.sample(now_ms);
        self.to = to;
        self.started_ms = now_ms;
    }

    pub fn sample(&self, now_ms: f64) -> Color32 {
        let elapsed = (now_ms - self.started_ms).max(0.0) as f32;
        let t = (elapsed / self.duration_ms).clamp(0.0, 1.0);
        mix(self.from, self.to, t)
    }

    pub fn is_animating(&self, now_ms: f64) -> bool {
        now_ms - self.started_ms < f64::from(self.duration_ms)
    }

    pub fn jump(&mut self, to: Color32, now_ms: f64) {
        self.from = to;
        self.to = to;
        self.started_ms = now_ms;
    }
}

/// `#RRGGBB` for the gallery (alpha is shown separately when it matters).
pub fn hex(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(rgba: &mut [u8], width: usize, height: usize, color: [u8; 4]) {
        for pixel in rgba.as_chunks_mut::<4>().0.iter_mut().take(width * height) {
            *pixel = color;
        }
    }

    #[test]
    fn luma_clamp_keeps_brightness_inside_the_band() {
        for input in [
            Color32::from_rgb(0, 0, 0),
            Color32::from_rgb(255, 255, 0),
            Color32::from_rgb(255, 255, 255),
            Color32::from_rgb(30, 40, 60),
        ] {
            let clamped = clamp_luma(input, 90, 200);
            let l = luma(clamped);
            assert!((90..=200).contains(&l), "{input:?} -> {clamped:?} luma {l}");
        }
    }

    #[test]
    fn mix_has_exact_endpoints_and_clamps() {
        let a = Color32::from_rgb(10, 20, 30);
        let b = Color32::from_rgb(200, 210, 220);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, -3.0), a);
        assert_eq!(mix(a, b, 9.0), b);
    }

    #[test]
    fn dominant_colour_prefers_saturated_pixels() {
        let mut rgba = vec![0_u8; 8 * 8 * 4];
        solid(&mut rgba, 8, 8, [128, 128, 128, 255]);
        for pixel in rgba.as_chunks_mut::<4>().0.iter_mut().take(20) {
            *pixel = [220, 30, 40, 255];
        }
        let dominant = dominant_rgba(&rgba, 8, 8).expect("dominant");
        assert!(dominant.r() > dominant.g(), "{dominant:?}");
        assert!(dominant.r() > 150, "{dominant:?}");
    }

    #[test]
    fn accent_is_mixed_and_luma_clamped() {
        let brand = Colours::dark().accent_brand;
        let mut rgba = vec![0_u8; 16 * 16 * 4];
        solid(&mut rgba, 16, 16, [0, 0, 255, 255]);
        let accent = accent_from_rgba(&rgba, 16, 16, brand);
        let l = luma(accent);
        assert!((90..=200).contains(&l), "luma {l} for {accent:?}");

        // A near-black frame cannot produce a near-black accent.
        let mut black = vec![0_u8; 16 * 16 * 4];
        solid(&mut black, 16, 16, [2, 2, 3, 255]);
        let accent = accent_from_rgba(&black, 16, 16, brand);
        assert!(luma(accent) >= 90);
    }

    #[test]
    fn tint_transition_is_linear_and_retargets_from_the_sample() {
        let mut tint = TintTransition::new(Color32::from_rgb(10, 10, 10), 600.0);
        let target = Color32::from_rgb(110, 110, 110);
        tint.retarget(target, 0.0);
        assert_eq!(tint.sample(0.0), Color32::from_rgb(10, 10, 10));
        assert_eq!(tint.sample(300.0), Color32::from_rgb(60, 60, 60));
        assert_eq!(tint.sample(600.0), target);
        assert!(tint.is_animating(599.0));
        assert!(!tint.is_animating(600.0));

        tint.retarget(Color32::from_rgb(210, 210, 210), 600.0);
        assert_eq!(tint.sample(600.0), target);
        assert_eq!(tint.sample(1200.0), Color32::from_rgb(210, 210, 210));
    }

    #[test]
    fn hex_is_uppercase_and_stable() {
        assert_eq!(hex(Color32::from_rgb(0xFE, 0x2C, 0x55)), "#FE2C55");
        assert_eq!(hex(Color32::from_rgb(0, 0, 0)), "#000000");
    }
}

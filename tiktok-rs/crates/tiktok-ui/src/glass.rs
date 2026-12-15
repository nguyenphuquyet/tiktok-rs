//! CPU pre-blurred glass backdrops with a hard four-panel budget.
//!
//! Spike 4 measured a 1080×600 panel at 8.29 ms on the GT 420 host and eight
//! panels at 16.69 ms, which is over the 16.6 ms frame budget. Phase 1 therefore
//! does what the spike validated rather than a per-frame framebuffer blur:
//!
//! 1. downsample the poster 4× (box filter),
//! 2. run three separable box-blur passes at the low resolution,
//! 3. upload that small texture once and crop it per panel with UVs,
//! 4. allow at most **four** blurred panels in one frame; the rest use an opaque
//!    tint instead of silently overspending the budget.
//!
//! This is a CPU pre-blur, not a GL shader. That is deliberate for Phase 1: it
//! is testable headlessly and it does not add a render-pass dependency before
//! the media path is authorized.

use egui::{Color32, ColorImage, Painter, Rect, TextureHandle};

use crate::poster::Poster;

/// Tracks how many blurred panels a frame has drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GlassBudget {
    max: usize,
    used: usize,
    fallbacks: usize,
}

impl GlassBudget {
    pub fn new(max: usize) -> Self {
        Self {
            max: max.max(1),
            used: 0,
            fallbacks: 0,
        }
    }

    /// Start a new frame.
    pub fn reset(&mut self) {
        self.used = 0;
        self.fallbacks = 0;
    }

    /// Ask for one blurred panel. Returns `false` once the cap is reached.
    pub fn try_blur(&mut self) -> bool {
        if self.used < self.max {
            self.used += 1;
            true
        } else {
            self.fallbacks += 1;
            false
        }
    }

    /// Record a deliberate solid panel (glass disabled, or no texture yet).
    pub fn decline(&mut self) {
        self.fallbacks += 1;
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn max(&self) -> usize {
        self.max
    }

    pub fn fallbacks(&self) -> usize {
        self.fallbacks
    }
}

/// A low-resolution blurred copy of a poster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preblurred {
    pub width: usize,
    pub height: usize,
    /// Row-major RGBA8 at the downsampled resolution.
    pub rgba: Vec<u8>,
    pub factor: usize,
    pub passes: usize,
}

impl Preblurred {
    pub fn image(&self) -> ColorImage {
        ColorImage::from_rgba_unmultiplied([self.width, self.height], &self.rgba)
    }

    /// Upload once; panels only sample this texture.
    pub fn texture(&self, context: &egui::Context, name: impl Into<String>) -> TextureHandle {
        context.load_texture(name, self.image(), egui::TextureOptions::LINEAR)
    }
}

/// Box-downsample then blur. The output is `width/factor` × `height/factor`.
pub fn preblur(poster: &Poster, factor: usize, passes: usize, radius: usize) -> Preblurred {
    let factor = factor.max(1);
    let low_w = (poster.width / factor).max(1);
    let low_h = (poster.height / factor).max(1);
    let mut low = downsample(
        &poster.rgba,
        poster.width,
        poster.height,
        low_w,
        low_h,
        factor,
    );

    let mut scratch = vec![0_u8; low.len()];
    let mut other = vec![0_u8; low.len()];
    let mut source_is_low = true;
    for _ in 0..passes.max(1) {
        if source_is_low {
            box_blur(&low, &mut scratch, &mut other, low_w, low_h, radius);
        } else {
            box_blur(&other, &mut scratch, &mut low, low_w, low_h, radius);
        }
        source_is_low = !source_is_low;
    }
    let rgba = if source_is_low { low } else { other };

    Preblurred {
        width: low_w,
        height: low_h,
        rgba,
        factor,
        passes: passes.max(1),
    }
}

fn downsample(
    src: &[u8],
    width: usize,
    height: usize,
    low_w: usize,
    low_h: usize,
    factor: usize,
) -> Vec<u8> {
    let mut out = vec![0_u8; low_w * low_h * 4];
    let count = (factor * factor) as u32;
    for y in 0..low_h {
        for x in 0..low_w {
            let mut acc = [0_u32; 4];
            for dy in 0..factor {
                let sy = (y * factor + dy).min(height - 1);
                for dx in 0..factor {
                    let sx = (x * factor + dx).min(width - 1);
                    let index = (sy * width + sx) * 4;
                    for channel in 0..4 {
                        acc[channel] += u32::from(src[index + channel]);
                    }
                }
            }
            let index = (y * low_w + x) * 4;
            for channel in 0..4 {
                out[index + channel] = (acc[channel] / count) as u8;
            }
        }
    }
    out
}

/// Separable box blur with clamped edges; one call does horizontal then vertical.
fn box_blur(
    src: &[u8],
    tmp: &mut [u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
) {
    let window = (2 * radius + 1) as u32;
    let radius_i = radius as isize;
    let clamp =
        |value: isize, length: usize| -> usize { value.clamp(0, length as isize - 1) as usize };

    for y in 0..height {
        let row = y * width * 4;
        for channel in 0..4 {
            let mut sum = 0_u32;
            for offset in -radius_i..=radius_i {
                let x = clamp(offset, width);
                sum += u32::from(src[row + x * 4 + channel]);
            }
            for x in 0..width {
                tmp[row + x * 4 + channel] = (sum / window) as u8;
                let add = clamp(x as isize + radius_i + 1, width);
                let sub = clamp(x as isize - radius_i, width);
                sum += u32::from(src[row + add * 4 + channel]);
                sum -= u32::from(src[row + sub * 4 + channel]);
            }
        }
    }

    // Vertical pass, reading the horizontal result.
    for x in 0..width {
        for channel in 0..4 {
            let mut sum = 0_u32;
            for offset in -radius_i..=radius_i {
                let y = clamp(offset, height);
                sum += u32::from(tmp[(y * width + x) * 4 + channel]);
            }
            for y in 0..height {
                dst[(y * width + x) * 4 + channel] = (sum / window) as u8;
                let add = clamp(y as isize + radius_i + 1, height);
                let sub = clamp(y as isize - radius_i, height);
                sum += u32::from(tmp[(add * width + x) * 4 + channel]);
                sum -= u32::from(tmp[(sub * width + x) * 4 + channel]);
            }
        }
    }
}

/// Paint the blurred texture, then a translucent tint over it.
///
/// The tint is what makes text legible; the texture only supplies the colour
/// drift of the frame behind the glass.
pub fn paint_blurred(
    painter: &Painter,
    rect: Rect,
    corner: u8,
    texture: &TextureHandle,
    uv: Rect,
    tint: Color32,
) {
    painter.image(texture.id(), rect, uv, Color32::WHITE);
    painter.rect_filled(rect, corner, tint);
}

/// Paint an opaque fallback with the same geometry.
pub fn paint_solid(painter: &Painter, rect: Rect, corner: u8, fill: Color32) {
    painter.rect_filled(rect, corner, fill);
}

/// The UV rectangle that maps a panel back onto the stage-sized backdrop.
pub fn uv_for_panel(panel: Rect, backdrop: Rect) -> Rect {
    if backdrop.width() <= 0.0 || backdrop.height() <= 0.0 {
        return Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0));
    }
    let min = egui::pos2(
        ((panel.min.x - backdrop.min.x) / backdrop.width()).clamp(0.0, 1.0),
        ((panel.min.y - backdrop.min.y) / backdrop.height()).clamp(0.0, 1.0),
    );
    let max = egui::pos2(
        ((panel.max.x - backdrop.min.x) / backdrop.width()).clamp(0.0, 1.0),
        ((panel.max.y - backdrop.min.y) / backdrop.height()).clamp(0.0, 1.0),
    );
    Rect::from_min_max(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poster;

    fn variance(rgba: &[u8]) -> f64 {
        let mut sum = 0.0;
        let mut sum_sq = 0.0;
        let mut count = 0.0;
        for pixel in rgba.as_chunks::<4>().0 {
            for &channel in &pixel[..3] {
                let value = f64::from(channel);
                sum += value;
                sum_sq += value * value;
                count += 1.0;
            }
        }
        let mean = sum / count;
        sum_sq / count - mean * mean
    }

    #[test]
    fn the_budget_never_exceeds_four_blurred_panels() {
        let mut budget = GlassBudget::new(4);
        for _ in 0..4 {
            assert!(budget.try_blur());
        }
        assert!(!budget.try_blur());
        assert!(!budget.try_blur());
        assert_eq!(budget.used(), 4);
        assert_eq!(budget.fallbacks(), 2);
        budget.reset();
        assert_eq!(budget.used(), 0);
        assert_eq!(budget.fallbacks(), 0);
        assert!(budget.try_blur());
    }

    #[test]
    fn preblur_downsample_geometry_and_monotonic_blur() {
        let poster = poster::placeholder("glass-test", 64, 112);
        let blurred = preblur(&poster, 4, 3, 6);
        assert_eq!(blurred.width, 16);
        assert_eq!(blurred.height, 28);
        assert_eq!(blurred.rgba.len(), 16 * 28 * 4);
        assert!(variance(&blurred.rgba) < variance(&poster.rgba));
    }

    #[test]
    fn a_uniform_poster_stays_uniform_after_blur() {
        let poster = Poster {
            width: 16,
            height: 16,
            rgba: [90, 120, 150, 255].repeat(16 * 16),
            accent: Color32::from_rgb(90, 120, 150),
        };
        let blurred = preblur(&poster, 4, 3, 4);
        for pixel in blurred.rgba.as_chunks::<4>().0 {
            assert_eq!(pixel, &[90, 120, 150, 255]);
        }
    }

    #[test]
    fn uv_mapping_is_relative_to_the_backdrop() {
        let backdrop = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 200.0));
        let panel = Rect::from_min_size(egui::pos2(25.0, 50.0), egui::vec2(50.0, 100.0));
        let uv = uv_for_panel(panel, backdrop);
        assert!((uv.min.x - 0.25).abs() < 1e-6);
        assert!((uv.min.y - 0.25).abs() < 1e-6);
        assert!((uv.max.x - 0.75).abs() < 1e-6);
        assert!((uv.max.y - 0.75).abs() < 1e-6);
    }
}

//! Deterministic placeholder artwork.
//!
//! Phase 1 has no decoded video and no network. The stage still needs something
//! with real colour, a real aspect ratio and a stable dominant colour, so this
//! module paints a poster from the item id alone: no clock, no RNG seed from the
//! OS, no files. The same id always produces the same bytes, which makes
//! screenshots and colour tests reproducible.
//!
//! The shapes are geometric and ours (gradient field, soft light pools, a
//! horizon band, vignette and grain). Nothing here copies a TikTok thumbnail.

use egui::Color32;

use crate::color;
use crate::tokens::Colours;

/// One generated poster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Poster {
    pub width: usize,
    pub height: usize,
    /// Row-major RGBA8.
    pub rgba: Vec<u8>,
    /// The usable accent derived from this image, already mixed and clamped.
    pub accent: Color32,
}

impl Poster {
    pub fn image(&self) -> egui::ColorImage {
        egui::ColorImage::from_rgba_unmultiplied([self.width, self.height], &self.rgba)
    }

    /// Wrap already-decoded RGBA pixels and derive the ambient accent from
    /// them. The binary decodes real CDN covers and passes the pixels here;
    /// the UI still owns no network or filesystem access.
    pub fn from_rgba(width: usize, height: usize, rgba: Vec<u8>) -> Self {
        let brand = Colours::dark().accent_brand;
        let accent = if width > 0
            && height > 0
            && width.checked_mul(height).and_then(|n| n.checked_mul(4)) == Some(rgba.len())
        {
            color::accent_from_rgba(&rgba, width, height, brand)
        } else {
            color::clamp_luma(brand, 90, 200)
        };
        Self {
            width,
            height,
            rgba,
            accent,
        }
    }
}

/// A small palette chosen from the id.
#[derive(Debug, Clone, Copy)]
struct Palette {
    top: [f32; 3],
    bottom: [f32; 3],
    glow_a: [f32; 3],
    glow_b: [f32; 3],
}

const PALETTES: [Palette; 6] = [
    // dusk / coral
    Palette {
        top: [0.10, 0.08, 0.16],
        bottom: [0.42, 0.10, 0.20],
        glow_a: [0.98, 0.35, 0.42],
        glow_b: [0.20, 0.75, 0.86],
    },
    // teal / sand
    Palette {
        top: [0.03, 0.13, 0.16],
        bottom: [0.10, 0.40, 0.38],
        glow_a: [0.35, 0.95, 0.86],
        glow_b: [0.96, 0.78, 0.40],
    },
    // violet / lime
    Palette {
        top: [0.11, 0.07, 0.19],
        bottom: [0.30, 0.14, 0.48],
        glow_a: [0.72, 0.54, 0.98],
        glow_b: [0.72, 0.94, 0.36],
    },
    // ocean / ice
    Palette {
        top: [0.03, 0.08, 0.18],
        bottom: [0.08, 0.26, 0.48],
        glow_a: [0.44, 0.72, 0.98],
        glow_b: [0.85, 0.96, 1.00],
    },
    // ember / gold
    Palette {
        top: [0.13, 0.06, 0.04],
        bottom: [0.52, 0.22, 0.06],
        glow_a: [0.98, 0.62, 0.24],
        glow_b: [0.98, 0.30, 0.46],
    },
    // forest / mint
    Palette {
        top: [0.04, 0.10, 0.07],
        bottom: [0.08, 0.34, 0.22],
        glow_a: [0.40, 0.90, 0.62],
        glow_b: [0.92, 0.96, 0.70],
    },
];

fn hash(seed: &str) -> u64 {
    let mut value = 0xcbf2_9ce4_8422_2325_u64;
    for byte in seed.as_bytes() {
        value ^= u64::from(*byte);
        value = value.wrapping_mul(0x0000_0100_0000_01B3);
    }
    value
}

fn next(state: &mut u64) -> f32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    (x >> 40) as f32 / f32::from(1_u16 << 8) / 65_536.0
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Paint a poster of `width`×`height` from `seed`.
pub fn placeholder(seed: &str, width: usize, height: usize) -> Poster {
    let width = width.max(2);
    let height = height.max(2);
    let mut state = hash(seed) | 1;
    let palette = PALETTES[(hash(seed) as usize) % PALETTES.len()];

    // Three light pools. Positions are in normalised coordinates.
    let mut pools = [[0.0_f32; 5]; 3];
    for pool in &mut pools {
        pool[0] = 0.15 + next(&mut state) * 0.70;
        pool[1] = 0.08 + next(&mut state) * 0.84;
        pool[2] = 0.16 + next(&mut state) * 0.30;
        pool[3] = if next(&mut state) < 0.5 { 0.0 } else { 1.0 };
        pool[4] = 0.20 + next(&mut state) * 0.32;
    }
    let horizon = 0.38 + next(&mut state) * 0.30;
    let band_tilt = (next(&mut state) - 0.5) * 0.35;
    let grain = 0.010 + next(&mut state) * 0.018;

    let mut rgba = vec![0_u8; width * height * 4];
    for y in 0..height {
        let v = y as f32 / (height - 1) as f32;
        let gradient = smoothstep(0.0, 1.0, v);
        let mut base = [0.0_f32; 3];
        for channel in 0..3 {
            base[channel] = lerp(palette.top[channel], palette.bottom[channel], gradient);
        }

        for x in 0..width {
            let u = x as f32 / (width - 1) as f32;
            let mut colour = base;

            // Soft light pools: add the palette glow with a radial falloff.
            for pool in &pools {
                let dx = (u - pool[0]) * 1.55;
                let dy = v - pool[1];
                let distance = (dx * dx + dy * dy).sqrt();
                let reach = pool[2];
                let influence = (1.0 - smoothstep(0.0, reach, distance)).powf(1.6) * pool[4];
                let target = if pool[3] < 0.5 {
                    palette.glow_a
                } else {
                    palette.glow_b
                };
                for channel in 0..3 {
                    colour[channel] = lerp(colour[channel], target[channel], influence);
                }
            }

            // A horizon band, slightly tilted, reads as a "scene".
            let band_v = v + (u - 0.5) * band_tilt;
            let band = 1.0 - smoothstep(0.0, 0.035, (band_v - horizon).abs());
            if band > 0.0 {
                for value in &mut colour {
                    *value = lerp(*value, 0.92, band * 0.22);
                }
            }

            // Corner vignette keeps captions legible at the bottom.
            let edge = ((u - 0.5).abs() * 1.15).max((v - 0.5).abs() * 1.05);
            let vignette = smoothstep(0.34, 0.78, edge);
            for value in &mut colour {
                *value *= 1.0 - vignette * 0.42;
            }

            // Deterministic grain. A cheap hash of x/y keeps it stable.
            let noise = {
                let mut n = (x as u64)
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    .wrapping_add((y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
                    .wrapping_add(hash(seed));
                n ^= n >> 29;
                n = n.wrapping_mul(0xBF58_476D_1CE4_E5B9);
                n ^= n >> 32;
                ((n & 0xFF) as f32 / 255.0 - 0.5) * 2.0 * grain
            };

            let index = (y * width + x) * 4;
            rgba[index] = to_u8(colour[0] + noise);
            rgba[index + 1] = to_u8(colour[1] + noise);
            rgba[index + 2] = to_u8(colour[2] + noise);
            rgba[index + 3] = 255;
        }
    }

    let brand = Colours::dark().accent_brand;
    let accent = color::accent_from_rgba(&rgba, width, height, brand);
    Poster {
        width,
        height,
        rgba,
        accent,
    }
}

/// A stable accent for an avatar without painting an image.
pub fn accent_for(seed: &str) -> Color32 {
    let brand = Colours::dark().accent_brand;
    let state = hash(seed);
    let r = (state & 0xFF) as u8;
    let g = ((state >> 8) & 0xFF) as u8;
    let b = ((state >> 16) & 0xFF) as u8;
    color::clamp_luma(color::mix(brand, Color32::from_rgb(r, g, b), 0.55), 90, 200)
}

/// The author's initial, or `?` when the handle is empty.
pub fn initial(handle: &str) -> String {
    handle
        .trim_start_matches('@')
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posters_are_deterministic_and_seed_sensitive() {
        let a = placeholder("7697248772358769938", 48, 84);
        let b = placeholder("7697248772358769938", 48, 84);
        let c = placeholder("7693113599358864647", 48, 84);
        assert_eq!(a, b);
        assert_ne!(a.rgba, c.rgba);
        assert_eq!(a.rgba.len(), 48 * 84 * 4);
        assert!(a.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }

    #[test]
    fn posters_are_not_flat_and_have_a_clamped_accent() {
        let poster = placeholder("gallery", 64, 112);
        let first = &poster.rgba[..3];
        let last = &poster.rgba[poster.rgba.len() - 4..poster.rgba.len() - 1];
        assert_ne!(first, last, "gradient should change across the poster");
        let l = color::luma(poster.accent);
        assert!((90..=200).contains(&l), "accent luma {l}");
    }

    #[test]
    fn accent_and_initial_are_stable() {
        assert_eq!(accent_for("alice"), accent_for("alice"));
        assert_ne!(accent_for("alice"), accent_for("bob"));
        assert_eq!(initial("@alice"), "A");
        assert_eq!(initial("@_9lives"), "9");
        assert_eq!(initial(""), "?");
    }

    #[test]
    fn from_rgba_derives_the_accent_from_decoded_pixels() {
        let rgba = [255, 80, 40, 255].repeat(4 * 4);
        let poster = Poster::from_rgba(4, 4, rgba);
        assert_eq!(poster.width, 4);
        assert_eq!(poster.height, 4);
        assert_eq!(poster.rgba.len(), 64);
        let l = color::luma(poster.accent);
        assert!((90..=200).contains(&l), "accent luma {l}");
        assert_eq!(poster.image().resolution(), [4, 4]);
        // Mismatched buffers do not panic; the accent falls back safely.
        let odd = Poster::from_rgba(4, 4, vec![0; 5]);
        let l = color::luma(odd.accent);
        assert!((90..=200).contains(&l), "fallback accent luma {l}");
    }
}

//! SPS VUI colour parsing and software YUV 4:2:0 → RGBA conversion.
//!
//! The converter uses the matrix and range signalled by the H.264 SPS VUI:
//! limited-range BT.709 for HD and BT.601 for SD are the defaults when VUI has
//! no colour description (ADR-0013). Coefficients are Q8 fixed point; full
//! rows of eight pixels use a safe SIMD path (`wide`) and the remainder uses
//! the scalar formula, so a 1080p frame stays inside the Phase 3 budget.

use wide::f32x8;

use crate::MediaError;

/// Matrix coefficients from the SPS VUI `matrix_coefficients` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matrix {
    Bt601,
    Bt709,
    Bt2020,
}

/// Colour description used to convert one video track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorInfo {
    pub matrix: Matrix,
    pub full_range: bool,
}

impl ColorInfo {
    /// Fallback when the SPS carries no VUI colour description.
    pub fn default_for_height(height: u32) -> Self {
        Self {
            matrix: if height >= 720 {
                Matrix::Bt709
            } else {
                Matrix::Bt601
            },
            full_range: false,
        }
    }

    fn from_sps(full_range: bool, matrix_coefficients: u8, default_hd: bool) -> Self {
        let matrix = match matrix_coefficients {
            1 => Matrix::Bt709,
            5 | 6 => Matrix::Bt601,
            9 | 10 => Matrix::Bt2020,
            _ => {
                if default_hd {
                    Matrix::Bt709
                } else {
                    Matrix::Bt601
                }
            }
        };
        Self { matrix, full_range }
    }
}

/// Parsed fields of an H.264 sequence parameter set that the player needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpsInfo {
    pub width: u32,
    pub height: u32,
    pub color: ColorInfo,
    pub profile_idc: u8,
    pub level_idc: u8,
    pub bit_depth_luma: u8,
}

struct BitReader {
    data: Vec<u8>,
    bit: usize,
}

impl BitReader {
    fn new(data: Vec<u8>) -> Self {
        Self { data, bit: 0 }
    }

    fn bits_left(&self) -> usize {
        self.data.len().saturating_mul(8).saturating_sub(self.bit)
    }

    fn read_bit(&mut self) -> Option<u32> {
        if self.bit >= self.data.len().saturating_mul(8) {
            return None;
        }
        let byte = self.data[self.bit / 8];
        let shift = 7 - (self.bit % 8);
        self.bit += 1;
        Some(u32::from((byte >> shift) & 1))
    }

    fn read_bits(&mut self, count: u32) -> Option<u32> {
        if count > 32 || self.bits_left() < count as usize {
            return None;
        }
        let mut value = 0_u32;
        for _ in 0..count {
            value = (value << 1) | self.read_bit()?;
        }
        Some(value)
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0_u32;
        while self.read_bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let suffix = if zeros == 0 {
            0
        } else {
            self.read_bits(zeros)?
        };
        ((1_u32 << zeros) - 1).checked_add(suffix)
    }

    fn se(&mut self) -> Option<i32> {
        let code = self.ue()?;
        if code % 2 == 0 {
            Some(-((code / 2) as i32))
        } else {
            Some(code.div_ceil(2) as i32)
        }
    }
}

/// Remove H.264 emulation-prevention bytes (`00 00 03` → `00 00`).
fn rbsp_unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0_usize;
    for &byte in nal {
        if zeros >= 2 && byte == 0x03 {
            zeros = 0;
            continue;
        }
        out.push(byte);
        if byte == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
    out
}

fn strip_start_code(nal: &[u8]) -> &[u8] {
    if let Some(rest) = nal.strip_prefix(&[0, 0, 0, 1]) {
        rest
    } else if let Some(rest) = nal.strip_prefix(&[0, 0, 1]) {
        rest
    } else {
        nal
    }
}

fn skip_scaling_list(reader: &mut BitReader, size: usize) -> Option<()> {
    let mut last = 8_i32;
    let mut next = 8_i32;
    for _ in 0..size {
        if next != 0 {
            let delta = reader.se()?;
            next = (last + delta + 256) % 256;
        }
        last = if next == 0 { last } else { next };
    }
    Some(())
}

fn high_profile(profile_idc: u8) -> bool {
    matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    )
}

/// Parse an Annex-B or single SPS NAL (with or without start code).
///
/// `default_hd` chooses the fallback matrix when VUI has no colour description.
pub fn parse_sps(sps: &[u8], default_hd: bool) -> Option<SpsInfo> {
    let nal = strip_start_code(sps);
    let (&header, body) = nal.split_first()?;
    if header & 0x1f != 7 {
        return None;
    }
    let mut reader = BitReader::new(rbsp_unescape(body));
    let profile_idc = reader.read_bits(8)? as u8;
    let _constraint_flags = reader.read_bits(8)?;
    let level_idc = reader.read_bits(8)? as u8;
    let _sps_id = reader.ue()?;

    let mut chroma_format_idc = 1_u32;
    let mut separate_colour_plane = false;
    let mut bit_depth_luma_minus8 = 0_u32;
    if high_profile(profile_idc) {
        chroma_format_idc = reader.ue()?;
        if chroma_format_idc > 3 {
            return None;
        }
        if chroma_format_idc == 3 {
            separate_colour_plane = reader.read_bit()? != 0;
        }
        bit_depth_luma_minus8 = reader.ue()?;
        let _bit_depth_chroma_minus8 = reader.ue()?;
        let _qpprime_y_zero_transform_bypass_flag = reader.read_bit()?;
        if reader.read_bit()? != 0 {
            let count = if chroma_format_idc == 3 { 12 } else { 8 };
            for index in 0..count {
                if reader.read_bit()? != 0 {
                    skip_scaling_list(&mut reader, if index < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    if bit_depth_luma_minus8 > 6 {
        return None;
    }
    let _log2_max_frame_num_minus4 = reader.ue()?;
    let pic_order_cnt_type = reader.ue()?;
    match pic_order_cnt_type {
        0 => {
            let _log2_max_pic_order_cnt_lsb_minus4 = reader.ue()?;
        }
        1 => {
            let _delta_pic_order_always_zero_flag = reader.read_bit()?;
            let _offset_for_non_ref_pic = reader.se()?;
            let _offset_for_top_to_bottom_field = reader.se()?;
            let cycle = reader.ue()?;
            if cycle > 256 {
                return None;
            }
            for _ in 0..cycle {
                let _offset = reader.se()?;
            }
        }
        2 => {}
        _ => return None,
    }
    let _max_num_ref_frames = reader.ue()?;
    let _gaps_in_frame_num_value_allowed_flag = reader.read_bit()?;
    let width_mbs = reader.ue()?.checked_add(1)?;
    let height_map_units = reader.ue()?.checked_add(1)?;
    let frame_mbs_only_flag = reader.read_bit()? != 0;
    if !frame_mbs_only_flag {
        let _mb_adaptive_frame_field_flag = reader.read_bit()?;
    }
    let _direct_8x8_inference_flag = reader.read_bit()?;
    let mut crop_left = 0_u32;
    let mut crop_right = 0_u32;
    let mut crop_top = 0_u32;
    let mut crop_bottom = 0_u32;
    if reader.read_bit()? != 0 {
        crop_left = reader.ue()?;
        crop_right = reader.ue()?;
        crop_top = reader.ue()?;
        crop_bottom = reader.ue()?;
    }

    let default_color = ColorInfo::default_for_height(if frame_mbs_only_flag { 1080 } else { 540 });
    let mut color = ColorInfo {
        matrix: if default_hd {
            Matrix::Bt709
        } else {
            default_color.matrix
        },
        full_range: false,
    };

    if reader.read_bit()? != 0 {
        // vui_parameters_present_flag
        if reader.read_bit()? != 0 {
            // aspect_ratio_info_present_flag
            let aspect_ratio_idc = reader.read_bits(8)?;
            if aspect_ratio_idc == 255 {
                let _sar_width = reader.read_bits(16)?;
                let _sar_height = reader.read_bits(16)?;
            }
        }
        if reader.read_bit()? != 0 {
            // overscan_info_present_flag
            let _overscan_appropriate_flag = reader.read_bit()?;
        }
        if reader.read_bit()? != 0 {
            // video_signal_type_present_flag
            let _video_format = reader.read_bits(3)?;
            let full_range = reader.read_bit()? != 0;
            let mut matrix_coefficients = 2_u8;
            if reader.read_bit()? != 0 {
                // colour_description_present_flag
                let _colour_primaries = reader.read_bits(8)?;
                let _transfer_characteristics = reader.read_bits(8)?;
                matrix_coefficients = reader.read_bits(8)? as u8;
            }
            color = ColorInfo::from_sps(full_range, matrix_coefficients, default_hd);
        }
    }

    let (crop_unit_x, crop_unit_y) = match (chroma_format_idc, separate_colour_plane) {
        (0, _) | (_, true) => (1_u32, (2 - u32::from(frame_mbs_only_flag)).max(1)),
        (1, false) => (2, 2 * (2 - u32::from(frame_mbs_only_flag))),
        (2, false) => (2, 2 - u32::from(frame_mbs_only_flag)),
        (3, false) => (1, 2 - u32::from(frame_mbs_only_flag)),
        _ => return None,
    };
    let width = width_mbs
        .checked_mul(16)?
        .checked_sub((crop_left + crop_right).checked_mul(crop_unit_x)?)?;
    let height = height_map_units
        .checked_mul(16)?
        .checked_mul(2 - u32::from(frame_mbs_only_flag))?
        .checked_sub((crop_top + crop_bottom).checked_mul(crop_unit_y)?)?;
    if width == 0 || height == 0 {
        return None;
    }
    Some(SpsInfo {
        width,
        height,
        color,
        profile_idc,
        level_idc,
        bit_depth_luma: (bit_depth_luma_minus8 + 8) as u8,
    })
}

/// Convert planar 8-bit YUV 4:2:0 to packed RGBA8.
///
/// Strides are in bytes. The output buffer is resized to `width * height * 4`.
#[allow(clippy::too_many_arguments)]
pub fn yuv420_to_rgba(
    y: &[u8],
    y_stride: usize,
    u: &[u8],
    u_stride: usize,
    v: &[u8],
    v_stride: usize,
    width: usize,
    height: usize,
    color: ColorInfo,
    out: &mut Vec<u8>,
) -> Result<(), MediaError> {
    if width == 0 || height == 0 {
        return Err(MediaError::Malformed("empty video geometry"));
    }
    let needed = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(MediaError::GeometryOverflow)?;
    let last_y = (height - 1)
        .checked_mul(y_stride)
        .and_then(|offset| offset.checked_add(width))
        .ok_or(MediaError::GeometryOverflow)?;
    let chroma_height = height.div_ceil(2);
    let chroma_width = width.div_ceil(2);
    let last_u = (chroma_height - 1)
        .checked_mul(u_stride)
        .and_then(|offset| offset.checked_add(chroma_width))
        .ok_or(MediaError::GeometryOverflow)?;
    let last_v = (chroma_height - 1)
        .checked_mul(v_stride)
        .and_then(|offset| offset.checked_add(chroma_width))
        .ok_or(MediaError::GeometryOverflow)?;
    if y.len() < last_y || u.len() < last_u || v.len() < last_v {
        return Err(MediaError::Malformed(
            "plane shorter than declared geometry",
        ));
    }

    out.clear();
    out.resize(needed, 255);

    // Q8 fixed-point coefficients. Limited range scales luma by 1.164.
    let (y_scale, y_offset, rv, gu, gv, bu) = match (color.matrix, color.full_range) {
        (Matrix::Bt601, false) => (298_i32, 16_i32, 409_i32, 100_i32, 208_i32, 516_i32),
        (Matrix::Bt709, false) => (298, 16, 459, 55, 136, 541),
        (Matrix::Bt2020, false) => (298, 16, 430, 48, 166, 548),
        (Matrix::Bt601, true) => (256, 0, 359, 88, 183, 454),
        (Matrix::Bt709, true) => (256, 0, 403, 48, 120, 475),
        (Matrix::Bt2020, true) => (256, 0, 378, 42, 146, 482),
    };

    // Eight pixels per row go through safe SIMD (`wide`), the remainder uses
    // the scalar pair path. Both use the same Q8 coefficients, so the SIMD
    // path is a throughput change only.
    let wide_width = width & !7;
    let y_scale_f = f32x8::splat(y_scale as f32 / 256.0);
    let y_offset_f = f32x8::splat(y_offset as f32);
    let rv_f = f32x8::splat(rv as f32 / 256.0);
    let gu_f = f32x8::splat(-(gu as f32) / 256.0);
    let gv_f = f32x8::splat(-(gv as f32) / 256.0);
    let bu_f = f32x8::splat(bu as f32 / 256.0);
    let half = f32x8::splat(0.5);
    let upper = f32x8::splat(255.0);
    let lower = f32x8::splat(0.0);

    for row in 0..height {
        let y_row = &y[row * y_stride..row * y_stride + width];
        let chroma_row = row / 2;
        let u_row = &u[chroma_row * u_stride..chroma_row * u_stride + chroma_width];
        let v_row = &v[chroma_row * v_stride..chroma_row * v_stride + chroma_width];
        let out_row = &mut out[row * width * 4..(row + 1) * width * 4];

        if wide_width >= 8 {
            let (y_chunks, _) = y_row[..wide_width].as_chunks::<8>();
            let (u_chunks, _) = u_row.as_chunks::<4>();
            let (v_chunks, _) = v_row.as_chunks::<4>();
            let (out_chunks, _) = out_row[..wide_width * 4].as_chunks_mut::<32>();
            for (((y_pixels, u_pixels), v_pixels), pixel_bytes) in y_chunks
                .iter()
                .zip(u_chunks.iter())
                .zip(v_chunks.iter())
                .zip(out_chunks.iter_mut())
            {
                let y_vec = (f32x8::from([
                    f32::from(y_pixels[0]),
                    f32::from(y_pixels[1]),
                    f32::from(y_pixels[2]),
                    f32::from(y_pixels[3]),
                    f32::from(y_pixels[4]),
                    f32::from(y_pixels[5]),
                    f32::from(y_pixels[6]),
                    f32::from(y_pixels[7]),
                ]) - y_offset_f)
                    * y_scale_f;
                let u_vec = f32x8::from([
                    f32::from(u_pixels[0]),
                    f32::from(u_pixels[0]),
                    f32::from(u_pixels[1]),
                    f32::from(u_pixels[1]),
                    f32::from(u_pixels[2]),
                    f32::from(u_pixels[2]),
                    f32::from(u_pixels[3]),
                    f32::from(u_pixels[3]),
                ]) - f32x8::splat(128.0);
                let v_vec = f32x8::from([
                    f32::from(v_pixels[0]),
                    f32::from(v_pixels[0]),
                    f32::from(v_pixels[1]),
                    f32::from(v_pixels[1]),
                    f32::from(v_pixels[2]),
                    f32::from(v_pixels[2]),
                    f32::from(v_pixels[3]),
                    f32::from(v_pixels[3]),
                ]) - f32x8::splat(128.0);
                let r = v_vec.mul_add(rv_f, y_vec);
                let g = v_vec.mul_add(gv_f, u_vec.mul_add(gu_f, y_vec));
                let b = u_vec.mul_add(bu_f, y_vec);
                let r = ((r.fast_min(upper).fast_max(lower)) + half).fast_trunc_int();
                let g = ((g.fast_min(upper).fast_max(lower)) + half).fast_trunc_int();
                let b = ((b.fast_min(upper).fast_max(lower)) + half).fast_trunc_int();
                let (r, g, b) = (r.as_array(), g.as_array(), b.as_array());
                for pixel in 0..8 {
                    let offset = pixel * 4;
                    pixel_bytes[offset] = r[pixel] as u8;
                    pixel_bytes[offset + 1] = g[pixel] as u8;
                    pixel_bytes[offset + 2] = b[pixel] as u8;
                    pixel_bytes[offset + 3] = 255;
                }
            }
        }

        for x in wide_width..width {
            let d = i32::from(u_row[x / 2]) - 128;
            let e = i32::from(v_row[x / 2]) - 128;
            let luma = y_scale * (i32::from(y_row[x]) - y_offset);
            let pixel = &mut out_row[x * 4..x * 4 + 4];
            pixel[0] = ((luma + rv * e + 128) >> 8).clamp(0, 255) as u8;
            pixel[1] = ((luma - gu * d - gv * e + 128) >> 8).clamp(0, 255) as u8;
            pixel[2] = ((luma + bu * d + 128) >> 8).clamp(0, 255) as u8;
            pixel[3] = 255;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(y: u8, u: u8, v: u8, color: ColorInfo) -> [u8; 4] {
        let mut out = Vec::new();
        yuv420_to_rgba(&[y], 1, &[u], 1, &[v], 1, 1, 1, color, &mut out).expect("convert");
        [out[0], out[1], out[2], out[3]]
    }

    #[test]
    fn limited_bt709_black_white_and_red() {
        let color = ColorInfo {
            matrix: Matrix::Bt709,
            full_range: false,
        };
        assert_eq!(pixel(16, 128, 128, color), [0, 0, 0, 255]);
        let white = pixel(235, 128, 128, color);
        assert_eq!(white, [255, 255, 255, 255]);
        let red = pixel(63, 102, 240, color);
        assert!(red[0] >= 254 && red[1] <= 2 && red[2] <= 2, "{red:?}");
    }

    #[test]
    fn full_range_bt601_maps_extremes() {
        let color = ColorInfo {
            matrix: Matrix::Bt601,
            full_range: true,
        };
        assert_eq!(pixel(0, 128, 128, color), [0, 0, 0, 255]);
        assert_eq!(pixel(255, 128, 128, color), [255, 255, 255, 255]);
        let green = pixel(150, 44, 21, color);
        assert!(
            green[1] >= 250 && green[0] <= 3 && green[2] <= 3,
            "{green:?}"
        );
    }

    #[test]
    fn supports_strided_odd_geometry() {
        let y = [16_u8, 235, 16, 0, 16, 235, 16, 0, 16, 235, 0, 0];
        let u = [128_u8; 6];
        let v = [128_u8; 6];
        let mut out = Vec::new();
        let color = ColorInfo {
            matrix: Matrix::Bt709,
            full_range: false,
        };
        yuv420_to_rgba(&y, 4, &u, 2, &v, 2, 3, 3, color, &mut out).expect("convert");
        assert_eq!(out.len(), 3 * 3 * 4);
        assert_eq!(&out[0..4], &[0, 0, 0, 255]);
        assert_eq!(&out[4..8], &[255, 255, 255, 255]);
        assert_eq!(out[3], 255);
    }

    #[test]
    fn rejects_short_planes() {
        let mut out = Vec::new();
        let color = ColorInfo {
            matrix: Matrix::Bt601,
            full_range: false,
        };
        assert!(
            yuv420_to_rgba(
                &[0; 3], 2, &[128; 2], 1, &[128; 2], 1, 2, 2, color, &mut out
            )
            .is_err()
        );
    }

    #[test]
    fn simd_rows_match_the_scalar_formula() {
        let (width, height) = (16, 2);
        let y: Vec<u8> = (0..width * height)
            .map(|index| (index * 17 % 256) as u8)
            .collect();
        let u: Vec<u8> = (0..width / 2 * height)
            .map(|index| 96 + (index * 5 % 40) as u8)
            .collect();
        let v: Vec<u8> = (0..width / 2 * height)
            .map(|index| 160 - (index * 3 % 40) as u8)
            .collect();
        let color = ColorInfo {
            matrix: Matrix::Bt709,
            full_range: false,
        };
        let mut out = Vec::new();
        yuv420_to_rgba(
            &y,
            width,
            &u,
            width / 2,
            &v,
            width / 2,
            width,
            height,
            color,
            &mut out,
        )
        .expect("convert");

        for row in 0..height {
            for x in 0..width {
                let y_sample = i32::from(y[row * width + x]) - 16;
                let d = i32::from(u[(row / 2) * (width / 2) + x / 2]) - 128;
                let e = i32::from(v[(row / 2) * (width / 2) + x / 2]) - 128;
                let luma = 298 * y_sample;
                let expected = [
                    ((luma + 459 * e + 128) >> 8).clamp(0, 255) as u8,
                    ((luma - 55 * d - 136 * e + 128) >> 8).clamp(0, 255) as u8,
                    ((luma + 541 * d + 128) >> 8).clamp(0, 255) as u8,
                    255,
                ];
                let offset = (row * width + x) * 4;
                let actual = &out[offset..offset + 4];
                for channel in 0..4 {
                    assert!(
                        actual[channel].abs_diff(expected[channel]) <= 1,
                        "pixel ({x},{row}) channel {channel}: {actual:?} vs {expected:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn parses_the_real_fixture_sps() {
        // SPS extracted from the authorised test clip's avcC.
        let sps = [
            0x67, 0x64, 0x00, 0x28, 0xac, 0xd9, 0x40, 0x44, 0x03, 0xc7, 0x97, 0xc0, 0x5a, 0x80,
            0x80, 0x80, 0xa0, 0x00, 0x00, 0x03, 0x00, 0x20, 0x00, 0x00, 0x07, 0x81, 0xe3, 0x06,
            0x32, 0xc0,
        ];
        let info = parse_sps(&sps, true).expect("sps");
        assert_eq!((info.width, info.height), (1080, 1920));
        assert_eq!(info.profile_idc, 100);
        assert_eq!(info.level_idc, 40);
        assert_eq!(info.color.matrix, Matrix::Bt709);
        assert!(!info.color.full_range);
    }

    #[test]
    fn malformed_sps_does_not_panic() {
        assert!(parse_sps(&[], true).is_none());
        assert!(parse_sps(&[0x68, 0, 0], true).is_none());
        assert!(parse_sps(&[0x67], true).is_none());
    }
}

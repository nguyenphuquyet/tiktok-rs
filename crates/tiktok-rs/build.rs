//! Build-time Windows resources: generate a multi-resolution `.ico` from the
//! 256 px source artwork and embed it (plus version metadata) in the binary.
//!
//! The script is a no-op for non-Windows targets, including cross-compiles
//! from a non-Windows host (the host target decides where build scripts run).

use std::env;
use std::path::PathBuf;

use png::{BitDepth, ColorType};

const SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
const SOURCE: &str = "../../assets/icon/icon-256.png";
const ICON_FILE: &str = "tiktok-rs.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={SOURCE}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source_path = manifest_dir.join(SOURCE);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let ico_path = out_dir.join(ICON_FILE);

    let source_png = std::fs::read(&source_path).unwrap_or_else(|error| {
        panic!("read {}: {error}", source_path.display());
    });
    let source = decode_source(&source_png).unwrap_or_else(|error| {
        panic!("decode {}: {error}", source_path.display());
    });
    if source.width != 256 || source.height != 256 {
        panic!(
            "expected a 256x256 icon source, got {}x{}",
            source.width, source.height
        );
    }
    let ico = build_ico(&source, &source_png);
    std::fs::write(&ico_path, &ico).unwrap_or_else(|error| {
        panic!("write {}: {error}", ico_path.display());
    });

    // RC parsers treat backslashes as escapes; forward slashes work with both
    // GNU windres and MSVC rc.exe.
    let icon_arg = ico_path.to_string_lossy().replace('\\', "/");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon(&icon_arg);
    resource.set("FileDescription", "tiktok-rs");
    resource.set("OriginalFilename", "tiktok-rs.exe");
    resource.compile().unwrap_or_else(|error| {
        panic!("compile Windows resource for {icon_arg}: {error}");
    });
}

struct SourceImage {
    width: u32,
    height: u32,
    /// Straight-alpha row-major RGBA pixels.
    pixels: Vec<u8>,
}

fn decode_source(bytes: &[u8]) -> Result<SourceImage, String> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let mut buffer = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| "icon buffer is too large".to_owned())?
    ];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| error.to_string())?;
    if info.bit_depth != BitDepth::Eight {
        return Err(format!("unsupported bit depth {:?}", info.bit_depth));
    }
    let raw = &buffer[..info.buffer_size()];
    let pixels = match info.color_type {
        ColorType::Rgba => raw.to_vec(),
        ColorType::Rgb => raw
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect(),
        other => return Err(format!("unsupported colour type {other:?}")),
    };
    let expected = info.width as usize * info.height as usize * 4;
    if pixels.len() != expected {
        return Err("icon pixel buffer is truncated".to_owned());
    }
    Ok(SourceImage {
        width: info.width,
        height: info.height,
        pixels,
    })
}

/// Build the ICO container: classic 32-bit DIB entries for every size below
/// 256 px (BGRA bottom-up pixels + 1-bit AND mask) and the source PNG verbatim
/// for the 256 px entry.
fn build_ico(source: &SourceImage, source_png: &[u8]) -> Vec<u8> {
    let mut images: Vec<(u32, Vec<u8>)> = Vec::with_capacity(SIZES.len());
    for size in SIZES {
        if size == 256 {
            images.push((size, source_png.to_vec()));
        } else {
            let rgba = downsample(source, size, size);
            images.push((size, dib_entry(size as usize, &rgba)));
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(&0_u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1_u16.to_le_bytes()); // type: icon
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + images.len() * 16;
    for (size, bytes) in &images {
        let dimension = if *size >= 256 { 0 } else { *size as u8 };
        out.push(dimension);
        out.push(dimension);
        out.push(0); // palette size
        out.push(0); // reserved
        out.extend_from_slice(&1_u16.to_le_bytes()); // colour planes
        out.extend_from_slice(&32_u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += bytes.len();
    }
    for (_, bytes) in &images {
        out.extend_from_slice(bytes);
    }
    out
}

/// One ICO image entry in the classic 32-bit DIB layout.
fn dib_entry(size: usize, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), size * size * 4);
    let mask_stride = size.div_ceil(32) * 4;
    let mask_len = mask_stride * size;
    let pixel_len = size * size * 4;
    let mut out = Vec::with_capacity(40 + pixel_len + mask_len);

    // BITMAPINFOHEADER: height counts both the XOR pixels and the AND mask.
    out.extend_from_slice(&40_u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&32_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&((pixel_len + mask_len) as u32).to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());

    // Bottom-up BGRA pixels with straight alpha.
    for y in (0..size).rev() {
        for x in 0..size {
            let index = (y * size + x) * 4;
            out.push(rgba[index + 2]);
            out.push(rgba[index + 1]);
            out.push(rgba[index]);
            out.push(rgba[index + 3]);
        }
    }

    // Bottom-up 1-bit AND mask (1 = transparent); rows are 32-bit aligned.
    for y in (0..size).rev() {
        let row_start = out.len();
        out.resize(row_start + mask_stride, 0);
        for x in 0..size {
            let index = (y * size + x) * 4;
            if rgba[index + 3] == 0 {
                out[row_start + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    out
}

/// Separable area-average downscale in premultiplied-alpha space, so
/// transparent pixels don't bleed dark fringes into the edges.
fn downsample(source: &SourceImage, width: u32, height: u32) -> Vec<u8> {
    if width == source.width && height == source.height {
        return source.pixels.clone();
    }
    let sw = source.width as usize;
    let sh = source.height as usize;
    let tw = width as usize;
    let th = height as usize;

    // Horizontal pass: (tw, sh) premultiplied [r, g, b, a] in 0..=1.
    let mut horizontal = vec![0.0_f32; tw * sh * 4];
    for y in 0..sh {
        for x in 0..tw {
            let start = x as f64 * sw as f64 / tw as f64;
            let end = (x + 1) as f64 * sw as f64 / tw as f64;
            let first = start.floor() as usize;
            let last = (end.ceil() as usize).min(sw);
            let mut acc = [0.0_f64; 4];
            let mut total = 0.0_f64;
            for sx in first..last {
                let weight = (end.min((sx + 1) as f64) - start.max(sx as f64)).max(0.0);
                if weight == 0.0 {
                    continue;
                }
                let index = (y * sw + sx) * 4;
                let alpha = f64::from(source.pixels[index + 3]) / 255.0;
                acc[0] += f64::from(source.pixels[index]) / 255.0 * alpha * weight;
                acc[1] += f64::from(source.pixels[index + 1]) / 255.0 * alpha * weight;
                acc[2] += f64::from(source.pixels[index + 2]) / 255.0 * alpha * weight;
                acc[3] += alpha * weight;
                total += weight;
            }
            let out = (y * tw + x) * 4;
            if total > 0.0 {
                for channel in 0..4 {
                    horizontal[out + channel] = (acc[channel] / total) as f32;
                }
            }
        }
    }

    // Vertical pass, then unpremultiply back to straight RGBA.
    let mut result = vec![0_u8; tw * th * 4];
    for y in 0..th {
        let start = y as f64 * sh as f64 / th as f64;
        let end = (y + 1) as f64 * sh as f64 / th as f64;
        let first = start.floor() as usize;
        let last = (end.ceil() as usize).min(sh);
        for x in 0..tw {
            let mut acc = [0.0_f64; 4];
            let mut total = 0.0_f64;
            for sy in first..last {
                let weight = (end.min((sy + 1) as f64) - start.max(sy as f64)).max(0.0);
                if weight == 0.0 {
                    continue;
                }
                let index = (sy * tw + x) * 4;
                for channel in 0..4 {
                    acc[channel] += f64::from(horizontal[index + channel]) * weight;
                }
                total += weight;
            }
            let out = (y * tw + x) * 4;
            if total > 0.0 {
                let alpha = (acc[3] / total).clamp(0.0, 1.0);
                let to_u8 = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
                if alpha > 0.0 {
                    result[out] = to_u8(acc[0] / total / alpha);
                    result[out + 1] = to_u8(acc[1] / total / alpha);
                    result[out + 2] = to_u8(acc[2] / total / alpha);
                    result[out + 3] = to_u8(alpha);
                }
            }
        }
    }
    result
}

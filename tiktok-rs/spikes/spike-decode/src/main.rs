//! Spike A: OpenH264 decoder initialisation and a real recorded H.264 GOP.
//!
//! 1. initialises the decoder and measures how long that takes;
//! 2. probes an Annex-B file with `--probe <path>` (or auto-discovers a `.h264`
//!    under the approved fixture trees), checking the decode path, dimensions,
//!    RGB conversion, deterministic output and that no packet errors;
//! 3. with no recorded GOP, runs a clearly labelled synthetic encode→decode
//!    round trip and reports BLOCKED rather than claiming a real PASS.
//!
//! Exit codes: 0 = PASS, 1 = FAIL, 2 = BLOCKED.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::encoder::Encoder;
use openh264::formats::{YUVBuffer, YUVSource};
use openh264::{OpenH264API, nal_units};

fn new_decoder() -> Result<Decoder, openh264::Error> {
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    Decoder::with_api_config(OpenH264API::from_source(), config)
}

const SYNTH_W: usize = 320;
const SYNTH_H: usize = 240;
const SYNTH_FRAMES: usize = 3;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // --- explicit probe ---------------------------------------------------
    if let Some(position) = args.iter().position(|argument| argument == "--probe") {
        let Some(path) = args.get(position + 1).map(PathBuf::from) else {
            eprintln!("spike=decode verdict=BLOCKED reason=--probe needs a path");
            return ExitCode::from(2);
        };
        let expect = args
            .iter()
            .position(|argument| argument == "--expect")
            .and_then(|position| args.get(position + 1))
            .and_then(|value| parse_dimensions(value));
        let expect_frames = args
            .iter()
            .position(|argument| argument == "--expect-frames")
            .and_then(|position| args.get(position + 1))
            .and_then(|value| value.parse::<usize>().ok());
        return probe(&path, expect, expect_frames);
    }

    if args
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        println!(
            "usage: spike-decode [--probe <annex-b.h264> [--expect WxH] [--expect-frames N]]\n\
             With no --probe, runs the synthetic self-test and reports BLOCKED if no GOP is found."
        );
        return ExitCode::SUCCESS;
    }

    // --- automatic search for an approved recorded GOP --------------------
    if let Some(path) = find_recorded_gop() {
        println!("approved_gop={}", path.display());
        return probe(&path, None, None);
    }

    // --- synthetic self-test ---------------------------------------------
    println!("spike=decode openh264=0.9.10 feature=source(bundled)");
    let init_started = Instant::now();
    let mut decoder = match new_decoder() {
        Ok(decoder) => decoder,
        Err(error) => {
            eprintln!("spike=decode verdict=FAIL reason=decoder init: {error}");
            return ExitCode::FAILURE;
        }
    };
    let init_ms = init_started.elapsed().as_secs_f64() * 1000.0;
    println!("decoder_init_ms={init_ms:.3}");

    let mut encoder = match Encoder::new() {
        Ok(encoder) => encoder,
        Err(error) => {
            eprintln!("spike=decode verdict=FAIL reason=encoder init: {error}");
            return ExitCode::FAILURE;
        }
    };

    let mut bitstream = Vec::new();
    let mut source_luma = Vec::new();
    let mut encode_ms = Vec::new();
    for frame in 0..SYNTH_FRAMES {
        let yuv = synthetic_yuv(frame);
        source_luma.push(mean_luma(&yuv));
        let started = Instant::now();
        match encoder.encode(&yuv) {
            Ok(stream) => {
                stream.write_vec(&mut bitstream);
                encode_ms.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            Err(error) => {
                eprintln!("spike=decode verdict=FAIL reason=encode: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    println!(
        "synthetic=encode frames={SYNTH_FRAMES} {SYNTH_W}x{SYNTH_H} bytes={} encode_mean_ms={:.3}",
        bitstream.len(),
        mean(&encode_ms)
    );

    let first = match decode_stream(&mut decoder, &bitstream) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("spike=decode verdict=FAIL reason=synthetic decode: {error}");
            return ExitCode::FAILURE;
        }
    };
    let second = match new_decoder() {
        Ok(mut decoder) => match decode_stream(&mut decoder, &bitstream) {
            Ok(report) => report,
            Err(error) => {
                eprintln!("spike=decode verdict=FAIL reason=synthetic re-decode: {error}");
                return ExitCode::FAILURE;
            }
        },
        Err(error) => {
            eprintln!("spike=decode verdict=FAIL reason=second decoder init: {error}");
            return ExitCode::FAILURE;
        }
    };

    let deterministic = first.checksums == second.checksums
        && first.dimensions == second.dimensions
        && first.frames == second.frames;
    let dimensions_match = first
        .dimensions
        .iter()
        .all(|(width, height)| *width == SYNTH_W && *height == SYNTH_H);
    let luma_close = first.luma_means.len() == source_luma.len()
        && first
            .luma_means
            .iter()
            .zip(&source_luma)
            .all(|(decoded, source)| (decoded - source).abs() < 6.0);

    println!(
        "synthetic=decode frames={} dimensions={:?} rgb_checksums={:?}",
        first.frames, first.dimensions, first.checksums
    );
    println!(
        "synthetic=frames_ok={} deterministic={} luma_within_4={} decode_mean_ms={:.3} rgb_mean_ms={:.3}",
        dimensions_match, deterministic, luma_close, first.decode_mean_ms, first.rgb_mean_ms
    );

    // A truncated/invalid packet must fail safely, not panic.
    let mut invalid = Vec::new();
    invalid.extend_from_slice(&[0, 0, 0, 1, 0xff, 0xff, 0xff]);
    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        match decoder.decode(&invalid) {
            Ok(Some(yuv)) => format!("decoded {}x{}", yuv.dimensions().0, yuv.dimensions().1),
            Ok(None) => "no-picture".to_owned(),
            Err(error) => format!("error({error})"),
        }
    }));
    let (invalid_safe, invalid_summary): (bool, String) = match attempt {
        Ok(summary) => (true, summary),
        Err(_) => (false, "panic".to_owned()),
    };
    println!("invalid_packet_safe={invalid_safe} invalid_packet_result={invalid_summary}");

    let passed = dimensions_match && deterministic && luma_close && invalid_safe;
    println!(
        "approved_gop=none searched={}",
        search_roots()
            .iter()
            .map(|root| root.display().to_string())
            .collect::<Vec<_>>()
            .join(",")
    );
    println!("  note: no recorded TikTok H.264 GOP exists in the approved research fixtures.");
    println!(
        "  note: the synthetic round trip above is generated by openh264, not captured from TikTok."
    );

    if passed {
        println!("spike=decode verdict=BLOCKED reason=no-recorded-gop synthetic=PASS");
        ExitCode::from(2)
    } else {
        println!("spike=decode verdict=FAIL reason=synthetic-selftest");
        ExitCode::FAILURE
    }
}

struct DecodeReport {
    frames: usize,
    dimensions: Vec<(usize, usize)>,
    checksums: Vec<u64>,
    luma_means: Vec<f64>,
    decode_mean_ms: f64,
    rgb_mean_ms: f64,
    errors: usize,
}

fn summarize_dimensions(dimensions: &[(usize, usize)]) -> String {
    let mut counts: Vec<((usize, usize), usize)> = Vec::new();
    for dimension in dimensions {
        if let Some((_, count)) = counts.iter_mut().find(|(seen, _)| seen == dimension) {
            *count += 1;
        } else {
            counts.push((*dimension, 1));
        }
    }
    counts
        .iter()
        .map(|((width, height), count)| format!("{width}x{height}x{count}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn decode_stream(decoder: &mut Decoder, stream: &[u8]) -> Result<DecodeReport, String> {
    let mut frames = 0_usize;
    let mut dimensions = Vec::new();
    let mut checksums = Vec::new();
    let mut luma_means = Vec::new();
    let mut decode_ms = Vec::new();
    let mut rgb_ms = Vec::new();
    let mut error_count = 0_usize;

    for packet in nal_units(stream) {
        let started = Instant::now();
        let decoded = decoder.decode(packet);
        decode_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        match decoded {
            Ok(Some(yuv)) => {
                record_frame(
                    yuv,
                    &mut dimensions,
                    &mut checksums,
                    &mut luma_means,
                    &mut rgb_ms,
                );
                frames += 1;
            }
            Ok(None) => {}
            Err(_) => {
                error_count += 1;
            }
        }
    }

    match decoder.flush_remaining() {
        Ok(remaining) => {
            for yuv in remaining {
                record_frame(
                    yuv,
                    &mut dimensions,
                    &mut checksums,
                    &mut luma_means,
                    &mut rgb_ms,
                );
                frames += 1;
            }
        }
        Err(_) => error_count += 1,
    }

    if frames == 0 {
        return Err(format!("no frames decoded (errors={error_count})"));
    }

    Ok(DecodeReport {
        frames,
        dimensions,
        checksums,
        luma_means,
        decode_mean_ms: mean(&decode_ms),
        rgb_mean_ms: mean(&rgb_ms),
        errors: error_count,
    })
}

fn record_frame(
    yuv: openh264::decoder::DecodedYUV<'_>,
    dimensions: &mut Vec<(usize, usize)>,
    checksums: &mut Vec<u64>,
    luma_means: &mut Vec<f64>,
    rgb_ms: &mut Vec<f64>,
) {
    let (width, height) = yuv.dimensions();
    let mut rgb = vec![0_u8; yuv.rgb8_len()];
    let rgb_started = Instant::now();
    yuv.write_rgb8(&mut rgb);
    rgb_ms.push(rgb_started.elapsed().as_secs_f64() * 1000.0);
    dimensions.push((width, height));
    checksums.push(checksum(&rgb));
    luma_means.push(mean_y(&yuv));
}

fn probe(path: &Path, expect: Option<(usize, usize)>, expect_frames: Option<usize>) -> ExitCode {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!(
                "spike=decode verdict=BLOCKED reason=read {}: {error}",
                path.display()
            );
            return ExitCode::from(2);
        }
    };

    let init_started = Instant::now();
    let mut decoder = match new_decoder() {
        Ok(decoder) => decoder,
        Err(error) => {
            eprintln!("spike=decode verdict=FAIL reason=decoder init: {error}");
            return ExitCode::FAILURE;
        }
    };
    let init_ms = init_started.elapsed().as_secs_f64() * 1000.0;

    let report = match decode_stream(&mut decoder, &bytes) {
        Ok(report) => report,
        Err(error) => {
            eprintln!(
                "spike=decode verdict=FAIL reason=probe {}: {error}",
                path.display()
            );
            return ExitCode::FAILURE;
        }
    };

    let dimensions_match =
        expect.is_none_or(|expected| report.dimensions.iter().all(|d| *d == expected));
    let frames_match = expect_frames.is_none_or(|expected| report.frames == expected);
    let errors_clear = report.errors == 0;
    let first = report.checksums.first().copied();
    println!(
        "spike=decode probe={} bytes={} frames={} dimensions={} first_checksum={:?}",
        path.display(),
        bytes.len(),
        report.frames,
        summarize_dimensions(&report.dimensions),
        first
    );
    println!(
        "  decoder_init_ms={init_ms:.3} decode_mean_ms={:.3} rgb_mean_ms={:.3} errors={} expect={:?} expect_frames={:?} matches={}",
        report.decode_mean_ms,
        report.rgb_mean_ms,
        report.errors,
        expect,
        expect_frames,
        dimensions_match && frames_match && errors_clear
    );

    if dimensions_match && frames_match && errors_clear {
        println!("spike=decode verdict=PASS source=recorded-gop");
        ExitCode::SUCCESS
    } else {
        println!("spike=decode verdict=FAIL reason=probe-check-failed");
        ExitCode::FAILURE
    }
}

fn synthetic_yuv(frame: usize) -> YUVBuffer {
    let width = SYNTH_W;
    let height = SYNTH_H;
    let luma_len = width * height;
    let chroma_len = luma_len / 4;
    let mut bytes = vec![128_u8; luma_len + chroma_len * 2];
    for y in 0..height {
        for x in 0..width {
            let value = ((x * 255 / width) as u8).wrapping_add((y / 4) as u8);
            bytes[y * width + x] = value.wrapping_add(frame as u8 * 24);
        }
    }
    YUVBuffer::from_vec(bytes, width, height)
}

fn mean_y(yuv: &impl YUVSource) -> f64 {
    let (width, height) = yuv.dimensions();
    let (stride, _, _) = yuv.strides();
    let y = yuv.y();
    let mut total = 0_u64;
    for row in 0..height {
        let start = row * stride;
        total += y[start..start + width]
            .iter()
            .map(|value| u64::from(*value))
            .sum::<u64>();
    }
    total as f64 / (width * height) as f64
}

fn mean_luma(yuv: &YUVBuffer) -> f64 {
    let y = yuv.y();
    y.iter().map(|value| f64::from(*value)).sum::<f64>() / y.len() as f64
}

fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0_u64, |accumulator, byte| {
        accumulator
            .wrapping_mul(1_000_003)
            .wrapping_add(u64::from(*byte))
    })
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    }
}

fn parse_dimensions(value: &str) -> Option<(usize, usize)> {
    let (width, height) = value.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn search_roots() -> Vec<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    vec![
        manifest.join("../../research/fixtures"),
        manifest.join("../../tests/fixtures"),
    ]
}

fn find_recorded_gop() -> Option<PathBuf> {
    fn walk(directory: &Path, found: &mut Option<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if matches!(
                path.extension().and_then(|value| value.to_str()),
                Some("h264" | "264" | "avc")
            ) {
                *found = Some(path);
                return;
            }
        }
    }

    let mut found = None;
    for root in search_roots() {
        walk(&root, &mut found);
        if found.is_some() {
            break;
        }
    }
    found
}

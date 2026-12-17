//! Native media: variant selection, bounded ISO-BMFF demux, OpenH264 decode,
//! VUI-aware YUV→RGBA conversion and a worker-thread playback engine.
//!
//! Phase 3 uses in-process H.264 (`openh264`) with software conversion and
//! `egui` texture upload, as accepted in `ADR-0013` after Spike 1 confirmed a
//! real 1080×1920 GOP decode. Phase 4 adds AAC-LC decode (`symphonia`), a
//! `cpal`/null audio sink and the audio-master clock. The crate owns no network
//! I/O and constructs no TikTok URL; callers supply a local file or fetched
//! bytes.

#![forbid(unsafe_code)]

pub mod audio;
pub mod color;
pub mod decode;
pub mod mp4;
pub mod player;
pub mod stream;

pub use audio::{AudioControl, AudioOutput, AudioOutputMode, AudioPipeline, AudioStatus};
pub use color::{ColorInfo, Matrix, SpsInfo, parse_sps, yuv420_to_rgba};
pub use decode::OpenH264Backend;
pub use mp4::{
    AudioTrack, AvcConfig, MetadataStep, Movie, Sample, VideoTrack, open_movie,
    parse_movie_metadata,
};
pub use player::{
    AudioInfo, DEFAULT_READY_FRAMES, MAX_READY_FRAMES, MIN_READY_FRAMES, PlaybackEngine,
    PlaybackSnapshot, PlayerOptions,
};
pub use stream::{MediaBuffer, read_sample};

/// Pixel layout of a decoded frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Planar 4:2:0, three planes in one buffer.
    I420,
    /// Packed 8-bit RGBA.
    Rgba,
}

/// One decoded frame, owned by the caller. No GPU handle lives here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub pts_ms: i64,
    pub data: Vec<u8>,
}

impl Frame {
    /// Expected byte length for the declared geometry, or `None` on overflow.
    pub fn expected_len(&self) -> Option<usize> {
        let pixels = (self.width as usize).checked_mul(self.height as usize)?;
        match self.format {
            PixelFormat::I420 => pixels.checked_mul(3).map(|n| n / 2),
            PixelFormat::Rgba => pixels.checked_mul(4),
        }
    }
}

/// Codec families observed in `bitrateInfo[].CodecType` (E20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Codec {
    H264,
    H265,
    Av1,
    Vp9,
    Unknown,
}

impl Codec {
    /// Map the wire spelling. Unrecognised values become [`Codec::Unknown`]
    /// rather than an error: a future codec should not drop the whole item.
    pub fn from_wire(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "h264" | "avc" | "avc1" => Codec::H264,
            "h265" | "hevc" | "hvc1" | "hev1" | "bytevc1" => Codec::H265,
            "av1" | "av01" => Codec::Av1,
            "vp9" | "vp09" => Codec::Vp9,
            _ => Codec::Unknown,
        }
    }
}

/// One playable variant, already detached from the parser's wire types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub url: String,
    pub width: u32,
    pub height: u32,
    /// Bits per second, as reported by `Bitrate` (not kbps).
    pub bitrate: u64,
    pub codec: Codec,
    pub gear_name: String,
}

impl Variant {
    pub fn new(
        url: impl Into<String>,
        width: u32,
        height: u32,
        bitrate: u64,
        codec: Codec,
        gear_name: impl Into<String>,
    ) -> Self {
        Self {
            url: url.into(),
            width,
            height,
            bitrate,
            codec,
            gear_name: gear_name.into(),
        }
    }
}

/// Selection policy from `NATIVE_MEDIA_ARCHITECTURE.md`:
///
/// * H.264 only, unless no H.264 variant exists;
/// * height at or below `max_height` (the cap is 1080 by default);
/// * highest height first, then highest bitrate;
/// * never invent a variant and never upscale.
pub fn select_variant(variants: &[Variant], max_height: u32) -> Option<&Variant> {
    let within_cap = |variant: &&Variant| variant.height <= max_height;
    let h264: Vec<&Variant> = variants
        .iter()
        .filter(within_cap)
        .filter(|variant| variant.codec == Codec::H264)
        .collect();
    let pool: Vec<&Variant> = if h264.is_empty() {
        variants.iter().filter(within_cap).collect()
    } else {
        h264
    };
    pool.into_iter().max_by(|left, right| {
        left.height
            .cmp(&right.height)
            .then(left.bitrate.cmp(&right.bitrate))
            .then(right.url.cmp(&left.url))
    })
}

/// A decoder. Tests use a fake backend; [`OpenH264Backend`] is the real one.
pub trait VideoBackend: Send {
    fn name(&self) -> &'static str;
    /// Decode one access unit. A `None` result means "no frame yet".
    fn decode(&mut self, sample: &[u8], pts_ms: i64) -> Result<Option<Frame>, MediaError>;
    /// Drain delayed pictures at end-of-stream (B-frame reordering).
    fn flush(&mut self) -> Result<Vec<Frame>, MediaError> {
        Ok(Vec::new())
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MediaError {
    #[error("codec is not supported by this backend: {0:?}")]
    UnsupportedCodec(Codec),
    #[error("malformed media: {0}")]
    Malformed(&'static str),
    #[error("unsupported media: {0}")]
    Unsupported(&'static str),
    #[error("decoder error: {0}")]
    Decoder(String),
    #[error("media i/o error: {0}")]
    Io(String),
    #[error("frame geometry overflow")]
    GeometryOverflow,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variant(url: &str, height: u32, bitrate: u64, codec: Codec) -> Variant {
        Variant::new(
            url,
            height * 9 / 16,
            height,
            bitrate,
            codec,
            format!("{height}p"),
        )
    }

    #[test]
    fn codec_spellings_are_normalised() {
        assert_eq!(Codec::from_wire("h264"), Codec::H264);
        assert_eq!(Codec::from_wire("AVC1"), Codec::H264);
        assert_eq!(Codec::from_wire("bytevc1"), Codec::H265);
        assert_eq!(Codec::from_wire("av01"), Codec::Av1);
        assert_eq!(Codec::from_wire("vp09"), Codec::Vp9);
        assert_eq!(Codec::from_wire("mystery"), Codec::Unknown);
    }

    #[test]
    fn h264_is_preferred_within_the_cap() {
        let variants = [
            variant("a", 540, 1_000, Codec::H264),
            variant("b", 1080, 4_000, Codec::H264),
            variant("c", 720, 3_000, Codec::H264),
        ];
        assert_eq!(select_variant(&variants, 1080).expect("variant").url, "b");
        assert_eq!(select_variant(&variants, 900).expect("variant").url, "c");
        assert_eq!(select_variant(&variants, 540).expect("variant").url, "a");
    }

    #[test]
    fn h264_wins_a_tie_against_a_higher_bitrate_other_codec() {
        let variants = [
            variant("h265", 720, 9_000, Codec::H265),
            variant("h264", 720, 5_000, Codec::H264),
        ];
        assert_eq!(
            select_variant(&variants, 1080).expect("variant").codec,
            Codec::H264
        );
    }

    #[test]
    fn bitrate_breaks_a_height_tie() {
        let variants = [
            variant("slow", 720, 2_000, Codec::H264),
            variant("fast", 720, 5_000, Codec::H264),
        ];
        assert_eq!(
            select_variant(&variants, 1080).expect("variant").url,
            "fast"
        );
    }

    #[test]
    fn no_variant_above_the_cap_is_ever_chosen() {
        let variants = [variant("only", 1080, 4_000, Codec::H264)];
        assert!(select_variant(&variants, 540).is_none());
        assert!(select_variant(&[], 1080).is_none());
    }

    #[test]
    fn frame_lengths_are_checked_without_overflow() {
        let frame = Frame {
            width: 576,
            height: 1024,
            format: PixelFormat::I420,
            pts_ms: 0,
            data: Vec::new(),
        };
        assert_eq!(frame.expected_len(), Some(576 * 1024 * 3 / 2));
        let huge = Frame {
            width: u32::MAX,
            height: u32::MAX,
            format: PixelFormat::Rgba,
            pts_ms: 0,
            data: Vec::new(),
        };
        assert_eq!(huge.expected_len(), None);
    }
}

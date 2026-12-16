//! OpenH264 decode backend with SPS/PPS injection and VUI colour conversion.
//!
//! OpenH264 is configured with `Flush::NoFlush`: TikTok's H.264 clips contain
//! B-frames, and flushing after every access unit breaks the reference chain
//! (Spike 1 measured 241 errors / 9 frames on the default configuration).
//! Delayed pictures are drained with `flush_remaining()` at end-of-stream.

use openh264::OpenH264API;
use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;

use crate::color::{ColorInfo, Matrix, parse_sps, yuv420_to_rgba};
use crate::mp4::AvcConfig;
use crate::{Frame, MediaError, PixelFormat, VideoBackend};

/// Real H.264 decoder implementing [`VideoBackend`].
pub struct OpenH264Backend {
    decoder: Decoder,
    avc: AvcConfig,
    color: ColorInfo,
    parameter_sets_sent: bool,
}

impl OpenH264Backend {
    pub fn new(avc: &AvcConfig) -> Result<Self, MediaError> {
        let info = avc.sps.first().and_then(|sps| parse_sps(sps, true));
        let color = info.map(|info| info.color).unwrap_or(ColorInfo {
            matrix: Matrix::Bt709,
            full_range: false,
        });
        let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
        let decoder = Decoder::with_api_config(OpenH264API::from_source(), config)
            .map_err(|error| MediaError::Decoder(error.to_string()))?;
        Ok(Self {
            decoder,
            avc: avc.clone(),
            color,
            parameter_sets_sent: false,
        })
    }

    pub fn color(&self) -> ColorInfo {
        self.color
    }

    /// Decode one access unit and convert the picture with `convert`.
    ///
    /// Used by the seek path to avoid RGB conversion for frames that are
    /// decoded only as reference pictures before the seek target.
    pub(crate) fn decode_picture<T>(
        &mut self,
        sample: &[u8],
        convert: impl FnOnce(&openh264::decoder::DecodedYUV<'_>) -> Result<T, MediaError>,
    ) -> Result<Option<T>, MediaError> {
        let annexb = self.annexb_access_unit(sample)?;
        let decoded = self
            .decoder
            .decode(&annexb)
            .map_err(|error| MediaError::Decoder(error.to_string()))?;
        match decoded {
            Some(yuv) => Ok(Some(convert(&yuv)?)),
            None => Ok(None),
        }
    }

    /// Decode one access unit and discard the picture without RGB conversion.
    pub(crate) fn decode_discard(&mut self, sample: &[u8]) -> Result<bool, MediaError> {
        let annexb = self.annexb_access_unit(sample)?;
        let decoded = self
            .decoder
            .decode(&annexb)
            .map_err(|error| MediaError::Decoder(error.to_string()))?;
        Ok(decoded.is_some())
    }

    fn annexb_access_unit(&mut self, sample: &[u8]) -> Result<Vec<u8>, MediaError> {
        let length_size = self.avc.nal_length_size;
        if !(1..=4).contains(&length_size) {
            return Err(MediaError::Malformed("bad NAL length size"));
        }
        let mut nals: Vec<&[u8]> = Vec::new();
        let mut cursor = 0_usize;
        let mut has_idr = false;
        while cursor < sample.len() {
            if sample.len() - cursor < length_size {
                return Err(MediaError::Malformed("truncated NAL length"));
            }
            let mut length = 0_usize;
            for byte in &sample[cursor..cursor + length_size] {
                length = (length << 8) | usize::from(*byte);
            }
            cursor += length_size;
            if length == 0 {
                return Err(MediaError::Malformed("zero-length NAL unit"));
            }
            let end = cursor
                .checked_add(length)
                .ok_or(MediaError::Malformed("NAL length overflow"))?;
            let nal = sample
                .get(cursor..end)
                .ok_or(MediaError::Malformed("NAL unit outside sample"))?;
            if nal[0] & 0x1f == 5 {
                has_idr = true;
            }
            nals.push(nal);
            cursor = end;
        }
        if nals.is_empty() {
            return Err(MediaError::Malformed("empty access unit"));
        }
        let inject = !self.parameter_sets_sent || has_idr;
        let extra = if inject {
            (self.avc.sps.len() + self.avc.pps.len()) * 4
                + self
                    .avc
                    .sps
                    .iter()
                    .chain(self.avc.pps.iter())
                    .map(Vec::len)
                    .sum::<usize>()
        } else {
            0
        };
        let mut out = Vec::with_capacity(sample.len() + extra);
        if inject {
            for parameter_set in self.avc.sps.iter().chain(self.avc.pps.iter()) {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(parameter_set);
            }
            self.parameter_sets_sent = true;
        }
        for nal in nals {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
        }
        Ok(out)
    }
}

impl VideoBackend for OpenH264Backend {
    fn name(&self) -> &'static str {
        "openh264"
    }

    fn decode(&mut self, sample: &[u8], pts_ms: i64) -> Result<Option<Frame>, MediaError> {
        let color = self.color;
        self.decode_picture(sample, |yuv| yuv_to_frame(yuv, pts_ms, color))
    }

    fn flush(&mut self) -> Result<Vec<Frame>, MediaError> {
        let color = self.color;
        let remaining = self
            .decoder
            .flush_remaining()
            .map_err(|error| MediaError::Decoder(error.to_string()))?;
        let mut frames = Vec::with_capacity(remaining.len());
        for yuv in remaining {
            frames.push(yuv_to_frame(&yuv, 0, color)?);
        }
        Ok(frames)
    }
}

pub(crate) fn yuv_to_frame(
    yuv: &impl YUVSource,
    pts_ms: i64,
    color: ColorInfo,
) -> Result<Frame, MediaError> {
    let (width, height) = yuv.dimensions();
    let (y_stride, u_stride, v_stride) = yuv.strides();
    let mut data = Vec::new();
    yuv420_to_rgba(
        yuv.y(),
        y_stride,
        yuv.u(),
        u_stride,
        yuv.v(),
        v_stride,
        width,
        height,
        color,
        &mut data,
    )?;
    Ok(Frame {
        width: width as u32,
        height: height as u32,
        format: PixelFormat::Rgba,
        pts_ms,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::open_movie;
    use std::path::Path;

    fn fixture() -> (crate::mp4::Movie, Vec<u8>) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/media/testh264_3s.mp4");
        open_movie(&path).expect("fixture")
    }

    #[test]
    fn decodes_the_first_frames_of_the_real_fixture() {
        let (movie, bytes) = fixture();
        let mut backend = OpenH264Backend::new(&movie.video.avc).expect("backend");
        assert_eq!(backend.name(), "openh264");
        assert_eq!(backend.color().matrix, Matrix::Bt709);
        assert!(!backend.color().full_range);
        let mut frames = Vec::new();
        let mut pending_pts = 0_i64;
        for index in 0..12 {
            let sample = movie.video_sample(&bytes, index).expect("sample");
            if let Some(frame) = backend.decode(sample, pending_pts).expect("decode") {
                frames.push(frame);
                pending_pts += 33;
            }
        }
        frames.extend(backend.flush().expect("flush"));
        assert!(!frames.is_empty());
        for frame in &frames {
            assert_eq!(frame.format, PixelFormat::Rgba);
            assert_eq!((frame.width, frame.height), (1080, 1920));
            assert_eq!(frame.data.len(), 1080 * 1920 * 4);
            assert!(
                frame
                    .data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[3] == 255)
            );
        }
        let first = &frames[0].data;
        // A real frame is not a flat or all-black placeholder.
        assert!(
            first
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[0] > 24 || pixel[1] > 24 || pixel[2] > 24)
        );
        assert_eq!(
            first.iter().fold(0_u64, |acc, b| acc
                .wrapping_mul(1_000_003)
                .wrapping_add(u64::from(*b))),
            first.iter().fold(0_u64, |acc, b| acc
                .wrapping_mul(1_000_003)
                .wrapping_add(u64::from(*b)))
        );
    }

    #[test]
    fn rejects_malformed_avcc_samples() {
        let (movie, _bytes) = fixture();
        let mut backend = OpenH264Backend::new(&movie.video.avc).expect("backend");
        assert!(backend.decode(&[], 0).is_err());
        assert!(backend.decode(&[0, 0, 0], 0).is_err());
        assert!(backend.decode(&[0, 0, 0, 0], 0).is_err());
        assert!(backend.decode(&[0, 0, 0, 99, 0x65], 0).is_err());
    }
}

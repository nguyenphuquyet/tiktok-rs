//! Bounded ISO-BMFF parser for progressive H.264/AAC MP4 files.
//!
//! Supports `ftyp/moov/trak/mdia/minf/stbl` with `stsd` (`avc1`/`avc3` + `avcC`,
//! `mp4a` + `esds`), `stts`, `ctts`, `stss`, `stsc`, `stsz`, `stco` and `co64`.
//! `sidx`/`moof`/`mvex` boxes are tolerated and skipped, not interpreted: a
//! fragmented-only file is rejected as unsupported rather than mis-parsed.
//! Every offset, count and arithmetic step is checked; media samples are
//! validated to lie inside the supplied buffer.

use std::collections::HashSet;
use std::path::Path;

use crate::{Codec, MediaError};

/// Upper bound on an MP4 accepted into memory.
pub const MAX_MEDIA_BYTES: usize = 64 * 1024 * 1024;
/// Upper bound on samples in one track.
pub const MAX_SAMPLES: usize = 2_000_000;
const MAX_BOXES: usize = 8_192;
const MAX_TABLE_ENTRIES: usize = 2_000_000;
const MAX_NAL_UNITS: usize = 64;

/// AVC decoder configuration from `avcC`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvcConfig {
    pub nal_length_size: usize,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

/// One sample (access unit for video) from a sample table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
    /// Decode timestamp in track timescale ticks.
    pub dts: i64,
    /// Composition/display timestamp in track timescale ticks.
    pub pts: i64,
    pub duration: u32,
    pub keyframe: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoTrack {
    pub codec: Codec,
    pub timescale: u32,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub samples: Vec<Sample>,
    pub avc: AvcConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    pub codec: &'static str,
    pub timescale: u32,
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<Sample>,
    /// Raw AAC AudioSpecificConfig from `esds`, needed by the decoder.
    pub config: Vec<u8>,
}

/// Parsed AAC AudioSpecificConfig, including explicit or implicit SBR/PS
/// signalling. `sample_rate`/`channels` in [`AudioTrack`] describe the decoded
/// output (e.g. HE-AACv2 at 44.1 kHz stereo); the decoder consumes the clean
/// AAC-LC core configuration derived here (e.g. 22.05 kHz mono).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AacConfig {
    /// Initial audio object type from the ASC (2 LC, 5 SBR, 29 PS, ...).
    pub object_type: u8,
    /// Core audio object type (2 = AAC-LC for the streams this crate plays).
    pub core_object_type: u8,
    pub core_sample_rate: u32,
    pub core_channels: u16,
    /// Original channelConfiguration nibble (1 mono, 2 stereo, ...).
    pub channel_config: u8,
    pub output_sample_rate: u32,
    pub output_channels: u16,
    /// Core frame length in samples (1024 for long frames).
    pub samples: u16,
    pub sbr_present: bool,
    pub ps_present: bool,
}

impl AacConfig {
    /// Container-level codec label shown in the UI.
    pub fn codec_label(&self) -> &'static str {
        if self.ps_present {
            "HE-AACv2"
        } else if self.sbr_present {
            "HE-AAC"
        } else if self.core_object_type == 2 {
            "AAC-LC"
        } else {
            "AAC"
        }
    }

    /// Build a clean AAC-LC AudioSpecificConfig for the core stream so a
    /// decoder that does not implement SBR/PS can decode the native core.
    pub fn clean_lc_asc(&self) -> Option<Vec<u8>> {
        if self.core_object_type != 2 || self.samples != 1024 || self.channel_config == 0 {
            return None;
        }
        if self.core_sample_rate == 0 || self.core_sample_rate >= (1 << 24) {
            return None;
        }
        let mut writer = BitWriter::new();
        writer.write_bits(2, 5); // AAC-LC
        match RATES.iter().position(|&rate| rate == self.core_sample_rate) {
            Some(index) => writer.write_bits(index as u32, 4),
            None => {
                writer.write_bits(15, 4);
                writer.write_bits(self.core_sample_rate, 24);
            }
        }
        writer.write_bits(u32::from(self.channel_config), 4);
        // GASpecificConfig: frameLengthFlag=0 (1024), dependsOnCoreCoder=0,
        // extensionFlag=0.
        writer.write_bits(0, 3);
        Some(writer.finish())
    }
}

const RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movie {
    pub video: VideoTrack,
    pub audio: Option<AudioTrack>,
    pub duration_ms: u64,
}

impl Movie {
    pub fn parse(bytes: &[u8]) -> Result<Self, MediaError> {
        if bytes.len() > MAX_MEDIA_BYTES {
            return Err(MediaError::Unsupported("media larger than in-memory cap"));
        }
        if bytes.len() < 8 {
            return Err(MediaError::Malformed("file shorter than a box header"));
        }
        let top = child_boxes(bytes, 0, bytes.len(), 0)?;
        let moov = top
            .iter()
            .find(|header| &header.kind == b"moov")
            .ok_or(MediaError::Malformed("missing moov box"))?;
        Self::parse_moov_payload(&bytes[moov.payload_start..moov.end], bytes.len() as u64)
    }

    fn parse_moov_payload(payload: &[u8], file_limit: u64) -> Result<Self, MediaError> {
        let moov_children = child_boxes(payload, 0, payload.len(), 1)?;
        let mut movie_timescale = None;
        let mut tracks = Vec::new();
        for child in &moov_children {
            match &child.kind {
                b"mvhd" => movie_timescale = parse_mvhd(payload, child),
                b"trak" => tracks.push(parse_trak(payload, child, movie_timescale, file_limit)?),
                _ => {}
            }
        }
        let mut video: Option<VideoTrack> = None;
        let mut audio: Option<AudioTrack> = None;
        let mut unsupported: Option<Codec> = None;
        for track in tracks {
            match track {
                ParsedTrack::Video(track) => {
                    if video.is_none() {
                        video = Some(track);
                    }
                }
                ParsedTrack::Audio(track) => {
                    if audio.is_none() {
                        audio = Some(track);
                    }
                }
                ParsedTrack::Unsupported(codec) => unsupported = Some(codec),
            }
        }
        let video = match video {
            Some(video) => video,
            None => {
                return Err(match unsupported {
                    Some(codec) => MediaError::UnsupportedCodec(codec),
                    None => MediaError::Malformed("no H.264 video track"),
                });
            }
        };
        if video.samples.is_empty() {
            return Err(MediaError::Unsupported("fragmented or empty video track"));
        }
        let mut duration_ms = video.duration_ms;
        if let Some(audio) = &audio {
            duration_ms = duration_ms.max(audio.duration_ms);
        }
        if let Some(timescale) = movie_timescale {
            // moov/mvhd duration is held only when track durations are absent.
            let _ = timescale;
        }
        Ok(Self {
            video,
            audio,
            duration_ms,
        })
    }

    /// Index of the latest sync sample at or before `target_ms` (clamped to 0).
    pub fn video_keyframe_index_at(&self, target_ms: u64) -> usize {
        let target = target_ms.min(self.duration_ms) as i64;
        self.video
            .samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.keyframe && self.video_pts_ms(sample) <= target)
            .map(|(index, _)| index)
            .next_back()
            .unwrap_or(0)
    }

    /// Presentation end timestamp of one video sample in milliseconds.
    pub fn video_sample_end_ms(&self, sample: &Sample) -> u64 {
        let start = self.video_pts_ms(sample).max(0) as u64;
        let duration = ticks_to_ms(i64::from(sample.duration), self.video.timescale).max(0) as u64;
        start.saturating_add(duration)
    }

    pub fn video_pts_ms(&self, sample: &Sample) -> i64 {
        ticks_to_ms(sample.pts, self.video.timescale)
    }

    pub fn video_sample<'a>(&self, bytes: &'a [u8], index: usize) -> Result<&'a [u8], MediaError> {
        sample_slice(bytes, &self.video.samples, index)
    }

    pub fn audio_sample<'a>(&self, bytes: &'a [u8], index: usize) -> Result<&'a [u8], MediaError> {
        let audio = self
            .audio
            .as_ref()
            .ok_or(MediaError::Malformed("no audio track"))?;
        sample_slice(bytes, &audio.samples, index)
    }

    pub fn audio_pts_ms(&self, sample: &Sample) -> Option<i64> {
        self.audio
            .as_ref()
            .map(|audio| ticks_to_ms(sample.pts, audio.timescale))
    }
}

/// One step of incremental metadata discovery. `Need` is a half-open byte
/// span (exclusive end) that must be supplied before parsing can continue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetadataStep {
    Ready(Movie),
    Need { start: u64, end: u64 },
}

/// Parse `ftyp`/other top-level boxes and `moov` from sparse byte ranges.
/// A tail `moov` is requested only after its box header is known; non-`moov`
/// payloads (such as `mdat`) are skipped instead of buffered.
pub fn parse_movie_metadata(
    ranges: &[(u64, &[u8])],
    total_len: Option<u64>,
) -> Result<MetadataStep, MediaError> {
    if let Some(total) = total_len
        && total > MAX_MEDIA_BYTES as u64
    {
        return Err(MediaError::Unsupported("media larger than in-memory cap"));
    }
    if total_len == Some(0) {
        return Err(MediaError::Malformed("file shorter than a box header"));
    }
    let mut cursor = 0_u64;
    let mut boxes = 0_usize;
    loop {
        if let Some(total) = total_len
            && cursor >= total
        {
            return Err(MediaError::Malformed("missing moov box"));
        }
        boxes += 1;
        if boxes > MAX_BOXES {
            return Err(MediaError::Malformed("too many boxes"));
        }
        let Some(header) = read_ranges(ranges, cursor, 8) else {
            return Ok(MetadataStep::Need {
                start: cursor,
                end: cursor.saturating_add(8),
            });
        };
        let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let kind = [header[4], header[5], header[6], header[7]];
        let (size, header_len) = if size32 == 1 {
            let Some(extended) = read_ranges(ranges, cursor + 8, 8) else {
                return Ok(MetadataStep::Need {
                    start: cursor + 8,
                    end: cursor + 16,
                });
            };
            let size = u64::from_be_bytes([
                extended[0],
                extended[1],
                extended[2],
                extended[3],
                extended[4],
                extended[5],
                extended[6],
                extended[7],
            ]);
            (size, 16_u64)
        } else if size32 == 0 {
            let Some(total) = total_len else {
                return Err(MediaError::Malformed("box extends to unknown file end"));
            };
            (total.saturating_sub(cursor), 8_u64)
        } else {
            (u64::from(size32), 8_u64)
        };
        if size < header_len {
            return Err(MediaError::Malformed("box smaller than its header"));
        }
        let end = cursor
            .checked_add(size)
            .ok_or(MediaError::Malformed("box size overflow"))?;
        if let Some(total) = total_len
            && end > total
        {
            return Err(MediaError::Malformed("box extends past file"));
        }
        if &kind == b"moov" {
            let payload_start = cursor + header_len;
            let payload_len = usize::try_from(end - payload_start)
                .map_err(|_| MediaError::Malformed("moov size overflow"))?;
            if payload_len > MAX_MEDIA_BYTES {
                return Err(MediaError::Unsupported("media larger than in-memory cap"));
            }
            let Some(payload) = read_ranges(ranges, payload_start, payload_len) else {
                return Ok(MetadataStep::Need {
                    start: payload_start,
                    end,
                });
            };
            let movie =
                Movie::parse_moov_payload(&payload, total_len.unwrap_or(MAX_MEDIA_BYTES as u64))?;
            return Ok(MetadataStep::Ready(movie));
        }
        cursor = end;
    }
}

fn read_ranges(ranges: &[(u64, &[u8])], offset: u64, len: usize) -> Option<Vec<u8>> {
    if len == 0 {
        return Some(Vec::new());
    }
    let end = offset.checked_add(len as u64)?;
    let mut out = vec![0_u8; len];
    let mut cursor = offset;
    while cursor < end {
        let mut best: Option<(u64, &[u8])> = None;
        for &(start, data) in ranges {
            if data.is_empty() {
                continue;
            }
            let seg_end = start.checked_add(data.len() as u64)?;
            if start <= cursor && cursor < seg_end {
                let reach = seg_end.min(end);
                if best.is_none_or(|(best_start, best_data)| {
                    best_start + (best_data.len() as u64) < reach
                }) {
                    best = Some((start, data));
                }
            }
        }
        let (start, data) = best?;
        let rel = usize::try_from(cursor - start).ok()?;
        let available = data.len().checked_sub(rel)?;
        let take = available.min(usize::try_from(end - cursor).ok()?);
        if take == 0 {
            return None;
        }
        let dst = usize::try_from(cursor - offset).ok()?;
        out[dst..dst + take].copy_from_slice(&data[rel..rel + take]);
        cursor += take as u64;
    }
    Some(out)
}

/// Read and parse an MP4 file, returning the parsed movie and its bytes.
pub fn open_movie(path: &Path) -> Result<(Movie, Vec<u8>), MediaError> {
    let metadata = std::fs::metadata(path).map_err(|error| MediaError::Io(error.to_string()))?;
    let length = usize::try_from(metadata.len())
        .map_err(|_| MediaError::Unsupported("media file too large"))?;
    if length > MAX_MEDIA_BYTES {
        return Err(MediaError::Unsupported(
            "media file larger than in-memory cap",
        ));
    }
    let bytes = std::fs::read(path).map_err(|error| MediaError::Io(error.to_string()))?;
    let movie = Movie::parse(&bytes)?;
    Ok((movie, bytes))
}

fn sample_slice<'a>(
    bytes: &'a [u8],
    samples: &[Sample],
    index: usize,
) -> Result<&'a [u8], MediaError> {
    let sample = samples
        .get(index)
        .ok_or(MediaError::Malformed("sample index out of range"))?;
    let start = usize::try_from(sample.offset)
        .map_err(|_| MediaError::Malformed("sample offset overflow"))?;
    let end = start
        .checked_add(sample.size as usize)
        .ok_or(MediaError::Malformed("sample end overflow"))?;
    bytes
        .get(start..end)
        .ok_or(MediaError::Malformed("sample outside file bounds"))
}

#[derive(Debug, Clone, Copy)]
struct BoxHeader {
    kind: [u8; 4],
    payload_start: usize,
    end: usize,
}

fn be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn be_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let slice = bytes.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn child_boxes(
    bytes: &[u8],
    start: usize,
    end: usize,
    depth: usize,
) -> Result<Vec<BoxHeader>, MediaError> {
    if depth > 16 {
        return Err(MediaError::Malformed("box nesting deeper than 16"));
    }
    if start > end || end > bytes.len() {
        return Err(MediaError::Malformed("box range outside file"));
    }
    let mut result = Vec::new();
    let mut cursor = start;
    while cursor < end {
        if result.len() >= MAX_BOXES {
            return Err(MediaError::Malformed("too many boxes"));
        }
        if end - cursor < 8 {
            return Err(MediaError::Malformed("truncated box header"));
        }
        let mut size = u64::from(be_u32(bytes, cursor).ok_or(MediaError::Malformed("box size"))?);
        let kind_slice = bytes
            .get(cursor + 4..cursor + 8)
            .ok_or(MediaError::Malformed("box type"))?;
        let kind = [kind_slice[0], kind_slice[1], kind_slice[2], kind_slice[3]];
        let mut header_len = 8_usize;
        if size == 1 {
            size = be_u64(bytes, cursor + 8)
                .ok_or(MediaError::Malformed("truncated largesize box"))?;
            header_len = 16;
        } else if size == 0 {
            size = (end - cursor) as u64;
        }
        if size < header_len as u64 {
            return Err(MediaError::Malformed("box smaller than its header"));
        }
        let box_end = usize::try_from(
            (cursor as u64)
                .checked_add(size)
                .ok_or(MediaError::Malformed("box size overflow"))?,
        )
        .map_err(|_| MediaError::Malformed("box size overflow"))?;
        if box_end > end || box_end < cursor {
            return Err(MediaError::Malformed("box extends past parent"));
        }
        result.push(BoxHeader {
            kind,
            payload_start: cursor + header_len,
            end: box_end,
        });
        cursor = box_end;
    }
    Ok(result)
}

enum ParsedTrack {
    Video(VideoTrack),
    Audio(AudioTrack),
    Unsupported(Codec),
}

fn parse_mvhd(bytes: &[u8], header: &BoxHeader) -> Option<u32> {
    let payload = &bytes[header.payload_start..header.end];
    let version = *payload.first()?;
    let offset = if version == 1 { 20 } else { 12 };
    be_u32(payload, offset)
}

fn parse_trak(
    bytes: &[u8],
    trak: &BoxHeader,
    _movie_timescale: Option<u32>,
    file_limit: u64,
) -> Result<ParsedTrack, MediaError> {
    let children = child_boxes(bytes, trak.payload_start, trak.end, 2)?;
    let mut tkhd_dims = (0_u32, 0_u32);
    let mut mdia: Option<&BoxHeader> = None;
    for child in &children {
        match &child.kind {
            b"tkhd" => {
                let len = child.end - child.payload_start;
                if len >= 8 {
                    let width_fixed = be_u32(bytes, child.end - 8).unwrap_or(0);
                    let height_fixed = be_u32(bytes, child.end - 4).unwrap_or(0);
                    tkhd_dims = (width_fixed >> 16, height_fixed >> 16);
                }
            }
            b"mdia" => mdia = Some(child),
            _ => {}
        }
    }
    let mdia = mdia.ok_or(MediaError::Malformed("trak without mdia"))?;
    let mdia_children = child_boxes(bytes, mdia.payload_start, mdia.end, 3)?;
    let mut timescale = 0_u32;
    let mut duration_ticks = 0_u64;
    let mut handler: Option<[u8; 4]> = None;
    let mut minf: Option<&BoxHeader> = None;
    for child in &mdia_children {
        match &child.kind {
            b"mdhd" => {
                let payload = &bytes[child.payload_start..child.end];
                let version = *payload.first().ok_or(MediaError::Malformed("empty mdhd"))?;
                let (ts_off, dur_off) = if version == 1 { (20, 24) } else { (12, 16) };
                timescale =
                    be_u32(payload, ts_off).ok_or(MediaError::Malformed("truncated mdhd"))?;
                duration_ticks = if version == 1 {
                    be_u64(payload, dur_off)
                        .ok_or(MediaError::Malformed("truncated mdhd duration"))?
                } else {
                    u64::from(
                        be_u32(payload, dur_off)
                            .ok_or(MediaError::Malformed("truncated mdhd duration"))?,
                    )
                };
            }
            b"hdlr" => {
                let payload = &bytes[child.payload_start..child.end];
                if payload.len() >= 12 {
                    handler = Some([payload[8], payload[9], payload[10], payload[11]]);
                }
            }
            b"minf" => minf = Some(child),
            _ => {}
        }
    }
    if timescale == 0 {
        return Err(MediaError::Malformed("track timescale is zero"));
    }
    let minf = minf.ok_or(MediaError::Malformed("mdia without minf"))?;
    let minf_children = child_boxes(bytes, minf.payload_start, minf.end, 4)?;
    let stbl = minf_children
        .iter()
        .find(|header| &header.kind == b"stbl")
        .ok_or(MediaError::Malformed("minf without stbl"))?;
    let stbl_children = child_boxes(bytes, stbl.payload_start, stbl.end, 5)?;
    match handler {
        Some([b'v', b'i', b'd', b'e']) => parse_video_track(
            bytes,
            &stbl_children,
            timescale,
            duration_ticks,
            tkhd_dims,
            file_limit,
        ),
        Some([b's', b'o', b'u', b'n']) => {
            match parse_audio_track(bytes, &stbl_children, timescale, duration_ticks, file_limit) {
                Ok(track) => Ok(track),
                Err(MediaError::Unsupported(message)) => {
                    let _ = message;
                    Ok(ParsedTrack::Unsupported(Codec::Unknown))
                }
                Err(error) => Err(error),
            }
        }
        _ => Ok(ParsedTrack::Unsupported(Codec::Unknown)),
    }
}

struct SampleTables {
    sizes: Vec<u32>,
    dts: Vec<i64>,
    cts_offsets: Vec<i64>,
    keys: Vec<bool>,
    offsets: Vec<u64>,
    duration_ticks: u64,
}

fn parse_sample_tables(
    bytes: &[u8],
    children: &[BoxHeader],
    timescale: u32,
    file_limit: u64,
) -> Result<SampleTables, MediaError> {
    let mut stts: Vec<(u32, u32)> = Vec::new();
    let mut ctts: Vec<(u32, i32)> = Vec::new();
    let mut has_ctts = false;
    let mut sync_numbers: Option<HashSet<u32>> = None;
    let mut sizes: Vec<u32> = Vec::new();
    let mut stsc: Vec<(u32, u32, u32)> = Vec::new();
    let mut chunk_offsets: Vec<u64> = Vec::new();

    for child in children {
        let payload = &bytes[child.payload_start..child.end];
        match &child.kind {
            b"stts" => {
                let count = be_u32(payload, 4).ok_or(MediaError::Malformed("stts count"))? as usize;
                if count > MAX_TABLE_ENTRIES || payload.len() < 8 + count.saturating_mul(8) {
                    return Err(MediaError::Malformed("malformed stts"));
                }
                stts.reserve(count);
                for index in 0..count {
                    let base = 8 + index * 8;
                    let sample_count =
                        be_u32(payload, base).ok_or(MediaError::Malformed("stts entry"))?;
                    let delta =
                        be_u32(payload, base + 4).ok_or(MediaError::Malformed("stts entry"))?;
                    stts.push((sample_count, delta));
                }
            }
            b"ctts" => {
                has_ctts = true;
                let _version = *payload.first().ok_or(MediaError::Malformed("empty ctts"))?;
                let count = be_u32(payload, 4).ok_or(MediaError::Malformed("ctts count"))? as usize;
                if count > MAX_TABLE_ENTRIES || payload.len() < 8 + count.saturating_mul(8) {
                    return Err(MediaError::Malformed("malformed ctts"));
                }
                ctts.reserve(count);
                for index in 0..count {
                    let base = 8 + index * 8;
                    let sample_count =
                        be_u32(payload, base).ok_or(MediaError::Malformed("ctts entry"))?;
                    let raw =
                        be_u32(payload, base + 4).ok_or(MediaError::Malformed("ctts entry"))?;
                    ctts.push((sample_count, raw as i32));
                }
            }
            b"stss" => {
                let count = be_u32(payload, 4).ok_or(MediaError::Malformed("stss count"))? as usize;
                if count > MAX_SAMPLES || payload.len() < 8 + count.saturating_mul(4) {
                    return Err(MediaError::Malformed("malformed stss"));
                }
                let mut set = HashSet::with_capacity(count);
                for index in 0..count {
                    let value = be_u32(payload, 8 + index * 4)
                        .ok_or(MediaError::Malformed("stss entry"))?;
                    if value == 0 || value as usize > MAX_SAMPLES {
                        return Err(MediaError::Malformed("stss sample number out of range"));
                    }
                    set.insert(value);
                }
                sync_numbers = Some(set);
            }
            b"stsz" => {
                let constant_size =
                    be_u32(payload, 4).ok_or(MediaError::Malformed("stsz sample_size"))?;
                let count = be_u32(payload, 8).ok_or(MediaError::Malformed("stsz count"))? as usize;
                if count > MAX_SAMPLES {
                    return Err(MediaError::Malformed("too many samples"));
                }
                sizes.reserve(count);
                if constant_size != 0 {
                    sizes.resize(count, constant_size);
                } else {
                    if payload.len() < 12 + count.saturating_mul(4) {
                        return Err(MediaError::Malformed("truncated stsz entries"));
                    }
                    for index in 0..count {
                        sizes.push(
                            be_u32(payload, 12 + index * 4)
                                .ok_or(MediaError::Malformed("stsz entry"))?,
                        );
                    }
                }
            }
            b"stsc" => {
                let count = be_u32(payload, 4).ok_or(MediaError::Malformed("stsc count"))? as usize;
                if count > MAX_TABLE_ENTRIES || payload.len() < 8 + count.saturating_mul(12) {
                    return Err(MediaError::Malformed("malformed stsc"));
                }
                stsc.reserve(count);
                for index in 0..count {
                    let base = 8 + index * 12;
                    let first_chunk =
                        be_u32(payload, base).ok_or(MediaError::Malformed("stsc entry"))?;
                    let samples_per_chunk =
                        be_u32(payload, base + 4).ok_or(MediaError::Malformed("stsc entry"))?;
                    let description =
                        be_u32(payload, base + 8).ok_or(MediaError::Malformed("stsc entry"))?;
                    if first_chunk == 0 || samples_per_chunk == 0 || description == 0 {
                        return Err(MediaError::Malformed("stsc entry has zero field"));
                    }
                    stsc.push((first_chunk, samples_per_chunk, description));
                }
            }
            b"stco" => {
                let count = be_u32(payload, 4).ok_or(MediaError::Malformed("stco count"))? as usize;
                if count > MAX_TABLE_ENTRIES || payload.len() < 8 + count.saturating_mul(4) {
                    return Err(MediaError::Malformed("malformed stco"));
                }
                chunk_offsets.reserve(count);
                for index in 0..count {
                    let offset = be_u32(payload, 8 + index * 4)
                        .ok_or(MediaError::Malformed("stco entry"))?;
                    chunk_offsets.push(u64::from(offset));
                }
            }
            b"co64" => {
                let count = be_u32(payload, 4).ok_or(MediaError::Malformed("co64 count"))? as usize;
                if count > MAX_TABLE_ENTRIES || payload.len() < 8 + count.saturating_mul(8) {
                    return Err(MediaError::Malformed("malformed co64"));
                }
                chunk_offsets.reserve(count);
                for index in 0..count {
                    let offset = be_u64(payload, 8 + index * 8)
                        .ok_or(MediaError::Malformed("co64 entry"))?;
                    chunk_offsets.push(offset);
                }
            }
            _ => {}
        }
    }

    let sample_count = sizes.len();
    if sample_count == 0 {
        return Err(MediaError::Malformed("sample table is empty"));
    }
    if stts.is_empty() || stsc.is_empty() || chunk_offsets.is_empty() {
        return Err(MediaError::Malformed("incomplete sample table"));
    }

    // Decode timestamps from stts.
    let mut dts = Vec::with_capacity(sample_count);
    let mut current_dts = 0_i64;
    for &(count, delta) in &stts {
        let count = count as usize;
        if dts.len().saturating_add(count) > sample_count {
            return Err(MediaError::Malformed("stts expands past sample count"));
        }
        for _ in 0..count {
            dts.push(current_dts);
            current_dts = current_dts
                .checked_add(i64::from(delta))
                .ok_or(MediaError::Malformed("decode timestamp overflow"))?;
        }
    }
    if dts.len() != sample_count {
        return Err(MediaError::Malformed("stts does not cover every sample"));
    }
    let duration_ticks = u64::try_from(current_dts).unwrap_or(0);

    // Composition offsets from ctts.
    let mut cts_offsets = Vec::with_capacity(sample_count);
    if has_ctts {
        for &(count, offset) in &ctts {
            let count = count as usize;
            if cts_offsets.len().saturating_add(count) > sample_count {
                return Err(MediaError::Malformed("ctts expands past sample count"));
            }
            cts_offsets.resize(cts_offsets.len() + count, i64::from(offset));
        }
        if cts_offsets.len() != sample_count {
            return Err(MediaError::Malformed("ctts does not cover every sample"));
        }
    } else {
        cts_offsets.resize(sample_count, 0);
    }

    // Sync samples: absent stss means every sample is a sync sample.
    let keys = match sync_numbers {
        Some(set) => (1..=sample_count)
            .map(|number| set.contains(&(number as u32)))
            .collect(),
        None => vec![true; sample_count],
    };

    // Sample offsets from stsc + chunk offsets.
    let mut offsets = Vec::with_capacity(sample_count);
    let mut stsc_index = 0_usize;
    let mut sample_index = 0_usize;
    for (chunk_index, &chunk_offset) in chunk_offsets.iter().enumerate() {
        let chunk_number = chunk_index as u32 + 1;
        while stsc_index + 1 < stsc.len() && stsc[stsc_index + 1].0 <= chunk_number {
            stsc_index += 1;
        }
        let entry = stsc
            .get(stsc_index)
            .ok_or(MediaError::Malformed("stsc missing chunk entry"))?;
        if entry.0 > chunk_number {
            return Err(MediaError::Malformed("stsc does not start at chunk 1"));
        }
        let samples_in_chunk = entry.1 as usize;
        let mut offset = chunk_offset;
        for _ in 0..samples_in_chunk {
            let size = *sizes.get(sample_index).ok_or(MediaError::Malformed(
                "stsc describes more samples than stsz",
            ))?;
            offsets.push(offset);
            offset = offset
                .checked_add(u64::from(size))
                .ok_or(MediaError::Malformed("sample offset overflow"))?;
            sample_index += 1;
        }
    }
    if sample_index != sample_count {
        return Err(MediaError::Malformed("stsc leaves samples without a chunk"));
    }
    for (index, &offset) in offsets.iter().enumerate() {
        let end = offset
            .checked_add(u64::from(sizes[index]))
            .ok_or(MediaError::Malformed("sample end overflow"))?;
        if end > file_limit {
            return Err(MediaError::Malformed("sample lies outside the file"));
        }
    }

    let _ = timescale;
    Ok(SampleTables {
        sizes,
        dts,
        cts_offsets,
        keys,
        offsets,
        duration_ticks,
    })
}

fn build_samples(tables: &SampleTables) -> Result<Vec<Sample>, MediaError> {
    let mut samples = Vec::with_capacity(tables.sizes.len());
    for index in 0..tables.sizes.len() {
        let dts = tables.dts[index];
        let pts = dts
            .checked_add(tables.cts_offsets[index])
            .ok_or(MediaError::Malformed("presentation timestamp overflow"))?;
        let duration = if index + 1 < tables.dts.len() {
            u32::try_from((tables.dts[index + 1] - dts).max(0)).unwrap_or(0)
        } else {
            u32::try_from(tables.duration_ticks.saturating_sub(dts.max(0) as u64)).unwrap_or(0)
        };
        samples.push(Sample {
            offset: tables.offsets[index],
            size: tables.sizes[index],
            dts,
            pts,
            duration,
            keyframe: tables.keys[index],
        });
    }
    Ok(samples)
}

fn parse_video_track(
    bytes: &[u8],
    children: &[BoxHeader],
    timescale: u32,
    mdhd_duration: u64,
    tkhd_dims: (u32, u32),
    file_limit: u64,
) -> Result<ParsedTrack, MediaError> {
    let stsd = children
        .iter()
        .find(|header| &header.kind == b"stsd")
        .ok_or(MediaError::Malformed("stbl without stsd"))?;
    let payload = &bytes[stsd.payload_start..stsd.end];
    let entry_count = be_u32(payload, 4).ok_or(MediaError::Malformed("stsd count"))?;
    if entry_count == 0 || payload.len() < 16 {
        return Err(MediaError::Malformed("stsd has no entry"));
    }
    let entry_start = stsd.payload_start + 8;
    let entry_size =
        be_u32(bytes, entry_start).ok_or(MediaError::Malformed("stsd entry size"))? as usize;
    if entry_size < 8 {
        return Err(MediaError::Malformed("stsd entry too small"));
    }
    let entry_end = entry_start
        .checked_add(entry_size)
        .ok_or(MediaError::Malformed("stsd entry overflow"))?;
    if entry_end > stsd.end {
        return Err(MediaError::Malformed("stsd entry outside box"));
    }
    let kind = bytes
        .get(entry_start + 4..entry_start + 8)
        .ok_or(MediaError::Malformed("stsd entry type"))?;
    if kind == b"hvc1" || kind == b"hev1" {
        return Ok(ParsedTrack::Unsupported(Codec::H265));
    }
    if kind == b"av01" {
        return Ok(ParsedTrack::Unsupported(Codec::Av1));
    }
    if kind != b"avc1" && kind != b"avc3" {
        return Ok(ParsedTrack::Unsupported(Codec::Unknown));
    }
    let entry_width =
        u32::from(be_u16(bytes, entry_start + 32).ok_or(MediaError::Malformed("avc1 width"))?);
    let entry_height =
        u32::from(be_u16(bytes, entry_start + 34).ok_or(MediaError::Malformed("avc1 height"))?);
    if entry_start + 86 > entry_end {
        return Err(MediaError::Malformed("truncated avc1 sample entry"));
    }
    let entry_children = child_boxes(bytes, entry_start + 86, entry_end, 6)?;
    let avcc = entry_children
        .iter()
        .find(|header| &header.kind == b"avcC")
        .ok_or(MediaError::Malformed("avc1 without avcC"))?;
    let avc = parse_avcc(&bytes[avcc.payload_start..avcc.end])?;
    let tables = parse_sample_tables(bytes, children, timescale, file_limit)?;
    let samples = build_samples(&tables)?;
    let duration_ms = {
        let from_mdhd = ticks_to_ms(i64::try_from(mdhd_duration).unwrap_or(i64::MAX), timescale);
        let from_samples = ticks_to_ms(tables.duration_ticks as i64, timescale);
        from_mdhd.max(from_samples).max(0) as u64
    };
    let width = if tkhd_dims.0 != 0 {
        tkhd_dims.0
    } else {
        entry_width
    };
    let height = if tkhd_dims.1 != 0 {
        tkhd_dims.1
    } else {
        entry_height
    };
    if width == 0 || height == 0 {
        return Err(MediaError::Malformed("video track has zero dimensions"));
    }
    Ok(ParsedTrack::Video(VideoTrack {
        codec: Codec::H264,
        timescale,
        duration_ms,
        width,
        height,
        samples,
        avc,
    }))
}

fn parse_avcc(payload: &[u8]) -> Result<AvcConfig, MediaError> {
    if payload.len() < 7 {
        return Err(MediaError::Malformed("avcC too short"));
    }
    if payload[0] != 1 {
        return Err(MediaError::Malformed("avcC unsupported version"));
    }
    let nal_length_size = usize::from(payload[4] & 0x03) + 1;
    let sps_count = usize::from(payload[5] & 0x1f);
    if sps_count == 0 || sps_count > MAX_NAL_UNITS {
        return Err(MediaError::Malformed("avcC SPS count out of range"));
    }
    let mut cursor = 6_usize;
    let mut sps = Vec::with_capacity(sps_count);
    for _ in 0..sps_count {
        let length =
            usize::from(be_u16(payload, cursor).ok_or(MediaError::Malformed("avcC SPS length"))?);
        cursor += 2;
        let end = cursor
            .checked_add(length)
            .ok_or(MediaError::Malformed("avcC SPS overflow"))?;
        if length == 0 || end > payload.len() {
            return Err(MediaError::Malformed("avcC SPS outside box"));
        }
        sps.push(payload[cursor..end].to_vec());
        cursor = end;
    }
    let pps_count = usize::from(
        *payload
            .get(cursor)
            .ok_or(MediaError::Malformed("avcC PPS count"))?,
    );
    cursor += 1;
    if pps_count == 0 || pps_count > MAX_NAL_UNITS {
        return Err(MediaError::Malformed("avcC PPS count out of range"));
    }
    let mut pps = Vec::with_capacity(pps_count);
    for _ in 0..pps_count {
        let length =
            usize::from(be_u16(payload, cursor).ok_or(MediaError::Malformed("avcC PPS length"))?);
        cursor += 2;
        let end = cursor
            .checked_add(length)
            .ok_or(MediaError::Malformed("avcC PPS overflow"))?;
        if length == 0 || end > payload.len() {
            return Err(MediaError::Malformed("avcC PPS outside box"));
        }
        pps.push(payload[cursor..end].to_vec());
        cursor = end;
    }
    Ok(AvcConfig {
        nal_length_size,
        sps,
        pps,
    })
}

fn parse_audio_track(
    bytes: &[u8],
    children: &[BoxHeader],
    timescale: u32,
    mdhd_duration: u64,
    file_limit: u64,
) -> Result<ParsedTrack, MediaError> {
    let stsd = children
        .iter()
        .find(|header| &header.kind == b"stsd")
        .ok_or(MediaError::Malformed("audio stbl without stsd"))?;
    let payload = &bytes[stsd.payload_start..stsd.end];
    let entry_count = be_u32(payload, 4).ok_or(MediaError::Malformed("audio stsd count"))?;
    if entry_count == 0 || payload.len() < 16 {
        return Err(MediaError::Malformed("audio stsd has no entry"));
    }
    let entry_start = stsd.payload_start + 8;
    let entry_size =
        be_u32(bytes, entry_start).ok_or(MediaError::Malformed("audio entry size"))? as usize;
    let entry_end = entry_start
        .checked_add(entry_size)
        .ok_or(MediaError::Malformed("audio entry overflow"))?;
    if entry_size < 36 || entry_end > stsd.end {
        return Err(MediaError::Malformed("audio sample entry out of bounds"));
    }
    let kind = &bytes[entry_start + 4..entry_start + 8];
    if kind != b"mp4a" {
        // A non-AAC audio track is parsed for timing only when sample tables
        // are valid; otherwise it is not playable and is omitted.
        return Err(MediaError::Unsupported("non-AAC audio track"));
    }
    let mut channels =
        be_u16(bytes, entry_start + 24).ok_or(MediaError::Malformed("mp4a channels"))?;
    let mut sample_rate =
        be_u32(bytes, entry_start + 32).ok_or(MediaError::Malformed("mp4a sample rate"))? >> 16;
    let mut codec = "AAC";
    let mut config = Vec::new();
    let entry_children = child_boxes(bytes, entry_start + 36, entry_end, 6)?;
    if let Some(esds) = entry_children.iter().find(|header| &header.kind == b"esds")
        && let Some(asc) = parse_esds_asc(&bytes[esds.payload_start..esds.end])
        && let Some(aac) = parse_aac_config(asc)
    {
        if aac.output_sample_rate != 0 {
            sample_rate = aac.output_sample_rate;
        }
        if aac.output_channels != 0 {
            channels = aac.output_channels;
        }
        codec = aac.codec_label();
        config.extend_from_slice(asc);
    }
    let tables = parse_sample_tables(bytes, children, timescale, file_limit)?;
    let samples = build_samples(&tables)?;
    let from_mdhd = ticks_to_ms(i64::try_from(mdhd_duration).unwrap_or(i64::MAX), timescale);
    let from_samples = ticks_to_ms(tables.duration_ticks as i64, timescale);
    let duration_ms = from_mdhd.max(from_samples).max(0) as u64;
    Ok(ParsedTrack::Audio(AudioTrack {
        codec,
        timescale,
        duration_ms,
        sample_rate,
        channels,
        samples,
        config,
    }))
}

fn parse_esds_asc(payload: &[u8]) -> Option<&[u8]> {
    // version + flags (4 bytes), then ES_Descriptor.
    let mut cursor = 4_usize;
    if *payload.get(cursor)? != 0x03 {
        return None;
    }
    cursor += 1;
    let (length, next) = descriptor_length(payload, cursor)?;
    let es_end = next.checked_add(length as usize)?.min(payload.len());
    cursor = next;
    if cursor + 3 > es_end {
        return None;
    }
    let flags = payload[cursor + 2];
    cursor += 3;
    if flags & 0x80 != 0 {
        cursor += 2;
    }
    if flags & 0x40 != 0 {
        let url_len = *payload.get(cursor)? as usize;
        cursor += 1 + url_len;
    }
    if flags & 0x20 != 0 {
        cursor += 2;
    }
    if cursor >= es_end || payload[cursor] != 0x04 {
        return None;
    }
    cursor += 1;
    let (length, next) = descriptor_length(payload, cursor)?;
    let dc_end = next.checked_add(length as usize)?.min(es_end);
    cursor = next;
    // objectTypeIndication(1) + streamType(1) + bufferSizeDB(3) +
    // maxBitrate(4) + avgBitrate(4)
    cursor += 13;
    if cursor >= dc_end || payload[cursor] != 0x05 {
        return None;
    }
    cursor += 1;
    let (length, next) = descriptor_length(payload, cursor)?;
    let end = next.checked_add(length as usize)?;
    payload.get(next..end)
}

fn descriptor_length(bytes: &[u8], mut cursor: usize) -> Option<(u32, usize)> {
    let mut value = 0_u32;
    for _ in 0..4 {
        let byte = *bytes.get(cursor)?;
        cursor += 1;
        value = (value << 7) | u32::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some((value, cursor));
        }
    }
    None
}

pub fn parse_aac_config(bytes: &[u8]) -> Option<AacConfig> {
    let mut reader = BitReader::new(bytes.to_vec());
    let object_type = read_audio_object_type(&mut reader)?;
    let initial_rate = read_sampling_frequency(&mut reader)?;
    if initial_rate == 0 {
        return None;
    }
    let channel_config = reader.read_bits(4)? as u8;
    let core_channels = channels_for_config(channel_config)?;
    let mut core_object_type = object_type;
    let mut output_rate = initial_rate;
    let mut sbr_present = false;
    let mut ps_present = false;
    if matches!(object_type, 5 | 29) {
        // Explicit HE-AAC / HE-AACv2 signalling: the first samplingFrequency
        // is the core rate, extensionSamplingFrequency is the output rate and
        // the next audioObjectType is the core codec (normally AAC-LC).
        sbr_present = true;
        ps_present = object_type == 29;
        let extension_rate = read_sampling_frequency(&mut reader)?;
        if extension_rate != 0 {
            output_rate = extension_rate;
        }
        let core_aot = read_audio_object_type(&mut reader)?;
        if core_aot == 22 {
            let _ = reader.read_bits(4)?;
        }
        core_object_type = core_aot;
    }
    let samples = if is_ga_object_type(core_object_type) {
        let short_frame = reader.read_bits(1)?;
        let depends_on_core = reader.read_bits(1)?;
        if depends_on_core == 1 {
            let _ = reader.read_bits(14)?;
        }
        let extension_flag = reader.read_bits(1)?;
        if extension_flag == 1 {
            if matches!(core_object_type, 17 | 19 | 20 | 23) {
                let _ = reader.read_bits(3)?;
            }
            let extension_flag3 = reader.read_bits(1)?;
            if extension_flag3 == 1 {
                return None;
            }
        }
        if matches!(core_object_type, 6 | 20) {
            let _ = reader.read_bits(3)?;
        }
        if short_frame == 1 { 960 } else { 1024 }
    } else {
        return None;
    };
    if !matches!(object_type, 5 | 29) && reader.remaining_bits() >= 16 {
        // Implicit backwards-compatible signalling: syncExtensionType 0x2B7
        // followed by extensionAudioObjectType 5 (SBR), sbrPresentFlag,
        // extensionSamplingFrequency and optionally 0x548/psPresentFlag.
        let sync = reader.read_bits(11)?;
        if sync == 0x2B7 {
            let extension_type = read_audio_object_type(&mut reader)?;
            match extension_type {
                5 => {
                    let present = reader.read_bits(1)?;
                    if present == 1 {
                        sbr_present = true;
                        let extension_rate = read_sampling_frequency(&mut reader)?;
                        if extension_rate != 0 {
                            output_rate = extension_rate;
                        }
                        if reader.remaining_bits() >= 12 {
                            let ps_sync = reader.read_bits(11)?;
                            if ps_sync == 0x548 {
                                let ps = reader.read_bits(1)?;
                                if ps == 1 {
                                    ps_present = true;
                                }
                            }
                        }
                    }
                }
                29 => {
                    sbr_present = true;
                    ps_present = true;
                    let present = reader.read_bits(1)?;
                    if present == 1 {
                        let extension_rate = read_sampling_frequency(&mut reader)?;
                        if extension_rate != 0 {
                            output_rate = extension_rate;
                        }
                    }
                    let _ = reader.read_bits(4);
                }
                _ => {}
            }
        }
    }
    let output_channels = if ps_present { 2 } else { core_channels as u16 };
    Some(AacConfig {
        object_type,
        core_object_type,
        core_sample_rate: initial_rate,
        core_channels: core_channels as u16,
        channel_config,
        output_sample_rate: output_rate,
        output_channels,
        samples,
        sbr_present,
        ps_present,
    })
}

fn read_audio_object_type(reader: &mut BitReader) -> Option<u8> {
    let value = reader.read_bits(5)?;
    if value == 31 {
        Some(32 + reader.read_bits(6)? as u8)
    } else {
        Some(value as u8)
    }
}

fn read_sampling_frequency(reader: &mut BitReader) -> Option<u32> {
    let index = reader.read_bits(4)? as usize;
    if index == 15 {
        reader.read_bits(24)
    } else {
        RATES.get(index).copied()
    }
}

fn channels_for_config(config: u8) -> Option<u8> {
    match config {
        1..=6 => Some(config),
        7 => Some(8),
        _ => None,
    }
}

fn is_ga_object_type(object_type: u8) -> bool {
    matches!(object_type, 1 | 2 | 3 | 6 | 17 | 19 | 20 | 21 | 22 | 23)
}

struct BitReader {
    data: Vec<u8>,
    bit: usize,
}

impl BitReader {
    fn new(data: Vec<u8>) -> Self {
        Self { data, bit: 0 }
    }

    fn remaining_bits(&self) -> usize {
        self.data.len().saturating_mul(8).saturating_sub(self.bit)
    }

    fn read_bits(&mut self, count: u32) -> Option<u32> {
        if count > 32 || self.bit.saturating_add(count as usize) > self.data.len() * 8 {
            return None;
        }
        let mut value = 0_u32;
        for _ in 0..count {
            let byte = self.data[self.bit / 8];
            let shift = 7 - (self.bit % 8);
            self.bit += 1;
            value = (value << 1) | u32::from((byte >> shift) & 1);
        }
        Some(value)
    }
}

struct BitWriter {
    bytes: Vec<u8>,
    bit: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit: 0,
        }
    }

    fn write_bits(&mut self, value: u32, count: u32) {
        for shift in (0..count).rev() {
            let index = self.bit / 8;
            if index == self.bytes.len() {
                self.bytes.push(0);
            }
            if (value >> shift) & 1 != 0 {
                self.bytes[index] |= 1 << (7 - (self.bit % 8));
            }
            self.bit += 1;
        }
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn ticks_to_ms(ticks: i64, timescale: u32) -> i64 {
    if timescale == 0 {
        return 0;
    }
    let value = i128::from(ticks) * 1000 / i128::from(timescale);
    i64::try_from(value).unwrap_or(if value < 0 { i64::MIN } else { i64::MAX })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{Matrix, parse_sps};

    fn fixture_path(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/media")
            .join(name)
    }

    #[test]
    fn parses_the_real_3s_fixture() {
        let path = fixture_path("testh264_3s.mp4");
        let (movie, bytes) = open_movie(&path).expect("parse fixture");
        assert_eq!(movie.video.codec, Codec::H264);
        assert_eq!(movie.video.width, 1080);
        assert_eq!(movie.video.height, 1920);
        assert_eq!(movie.video.timescale, 15360);
        assert_eq!(movie.video.samples.len(), 92);
        assert_eq!(movie.duration_ms, 3066);
        assert_eq!(movie.video.duration_ms, 3066);
        assert!(movie.video.samples[0].keyframe);
        assert_eq!(movie.video.avc.nal_length_size, 4);
        assert_eq!(movie.video.avc.sps.len(), 1);
        assert_eq!(movie.video.avc.pps.len(), 1);
        let sps = parse_sps(&movie.video.avc.sps[0], true).expect("SPS");
        assert_eq!((sps.width, sps.height), (1080, 1920));
        assert_eq!(sps.color.matrix, Matrix::Bt709);
        assert!(!sps.color.full_range);
        let first = movie.video_sample(&bytes, 0).expect("sample 0");
        assert_eq!(first.len(), movie.video.samples[0].size as usize);
        // The clip has B-frames: decode-order PTS is not monotonic.
        assert!(
            movie
                .video
                .samples
                .windows(2)
                .any(|pair| pair[0].pts > pair[1].pts)
        );
        let audio = movie.audio.as_ref().expect("audio track");
        assert_eq!(audio.codec, "AAC-LC");
        assert_eq!(audio.sample_rate, 44100);
        assert_eq!(audio.channels, 2);
        assert_eq!(audio.timescale, 44100);
        assert_eq!(audio.samples.len(), 131);
        assert!(!audio.config.is_empty());
        assert!(movie.audio_sample(&bytes, 0).is_ok());
        assert!(movie.audio_pts_ms(&audio.samples[5]).is_some());
        assert_eq!(
            movie.video_pts_ms(&movie.video.samples[0]),
            ticks_to_ms(movie.video.samples[0].pts, movie.video.timescale)
        );
    }

    #[test]
    fn parses_the_short_gop_bench_fixture() {
        let path = fixture_path("testh264_seek.mp4");
        let (movie, bytes) = open_movie(&path).expect("parse bench fixture");
        assert_eq!(movie.video.codec, Codec::H264);
        assert_eq!((movie.video.width, movie.video.height), (1080, 1920));
        assert_eq!(movie.video.samples.len(), 444);
        assert!((14_800..=14_900).contains(&movie.duration_ms));
        let keyframes: Vec<usize> = movie
            .video
            .samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.keyframe)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(keyframes.len(), 30);
        assert!(
            keyframes.windows(2).all(|pair| pair[1] - pair[0] == 15),
            "expected a keyframe every 15 samples, got {keyframes:?}"
        );
        assert!(movie.video_sample(&bytes, 100).is_ok());
    }

    #[test]
    fn rejects_truncated_and_malformed_inputs_without_panicking() {
        assert!(Movie::parse(&[]).is_err());
        assert!(Movie::parse(&[0; 8]).is_err());
        assert!(Movie::parse(&[0, 0, 0, 0, b'f', b't', b'y', b'p']).is_err());
        let (_, bytes) = open_movie(&fixture_path("testh264_3s.mp4")).expect("fixture");
        for cut in [10, 64, 512, 2048, 32_768, bytes.len() / 2, bytes.len() - 1] {
            let _ = Movie::parse(&bytes[..cut]);
        }
        // Corrupt the ftyp box size to claim a huge box.
        let mut bad = bytes.clone();
        bad[0..4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(Movie::parse(&bad).is_err());
    }

    #[test]
    fn parses_aac_lc_and_explicit_he_aac_configurations() {
        let lc = parse_aac_config(&[0x12, 0x10]).expect("AAC-LC config");
        assert_eq!(lc.codec_label(), "AAC-LC");
        assert_eq!((lc.core_sample_rate, lc.core_channels), (44_100, 2));
        assert_eq!((lc.output_sample_rate, lc.output_channels), (44_100, 2));
        assert!(!lc.sbr_present && !lc.ps_present);
        assert_eq!(lc.clean_lc_asc(), Some(vec![0x12, 0x10]));

        let sbr = parse_aac_config(&[0x2B, 0x8A, 0x08, 0x00]).expect("HE-AAC config");
        assert_eq!(sbr.codec_label(), "HE-AAC");
        assert_eq!((sbr.core_sample_rate, sbr.core_channels), (22_050, 1));
        assert_eq!((sbr.output_sample_rate, sbr.output_channels), (44_100, 1));
        assert!(sbr.sbr_present && !sbr.ps_present);
        assert_eq!(sbr.clean_lc_asc(), Some(vec![0x13, 0x88]));

        let ps = parse_aac_config(&[0xEB, 0x8A, 0x08, 0x00]).expect("HE-AACv2 config");
        assert_eq!(ps.codec_label(), "HE-AACv2");
        assert_eq!((ps.core_sample_rate, ps.core_channels), (22_050, 1));
        assert_eq!((ps.output_sample_rate, ps.output_channels), (44_100, 2));
        assert!(ps.sbr_present && ps.ps_present);
        assert_eq!(ps.clean_lc_asc(), Some(vec![0x13, 0x88]));
    }

    #[test]
    fn parses_implicit_sbr_and_ps_sync_extension() {
        let mut writer = BitWriter::new();
        writer.write_bits(2, 5); // AAC-LC
        writer.write_bits(7, 4); // 22050 Hz core
        writer.write_bits(1, 4); // mono core
        writer.write_bits(0, 3); // GA flags
        writer.write_bits(0x2B7, 11);
        writer.write_bits(5, 5); // SBR
        writer.write_bits(1, 1); // sbrPresentFlag
        writer.write_bits(4, 4); // 44100 Hz extension rate
        writer.write_bits(0x548, 11);
        writer.write_bits(1, 1); // psPresentFlag
        let bytes = writer.finish();
        let config = parse_aac_config(&bytes).expect("implicit HE-AACv2 config");
        assert_eq!(config.codec_label(), "HE-AACv2");
        assert_eq!((config.core_sample_rate, config.core_channels), (22_050, 1));
        assert_eq!(
            (config.output_sample_rate, config.output_channels),
            (44_100, 2)
        );
        assert!(config.sbr_present && config.ps_present);
        assert_eq!(config.clean_lc_asc(), Some(vec![0x13, 0x88]));
    }

    #[test]
    fn checks_sample_bounds_and_indexes() {
        let (movie, bytes) = open_movie(&fixture_path("testh264_3s.mp4")).expect("fixture");
        assert!(
            movie
                .video_sample(&bytes, movie.video.samples.len())
                .is_err()
        );
        let mut broken = movie.clone();
        broken.video.samples[0].offset = bytes.len() as u64;
        assert!(broken.video_sample(&bytes, 0).is_err());
    }

    #[test]
    fn incremental_metadata_discovers_a_trailing_moov_from_sparse_ranges() {
        let bytes = std::fs::read(fixture_path("testh264_3s.mp4")).expect("fixture");
        let total = bytes.len() as u64;
        let prefix: &[u8] = &bytes[..64];
        let ranges = [(0_u64, prefix)];

        // Only ftyp/free/mdat header are known: mdat is skipped without
        // buffering it, and the parser asks for the tail moov header.
        let step = parse_movie_metadata(&ranges, Some(total)).expect("step 1");
        let MetadataStep::Need { start, end } = step else {
            panic!("expected a tail moov header request, got {step:?}");
        };
        assert_eq!(end, start + 8);
        let header = &bytes[start as usize..end as usize];

        // With the box header available the parser asks for the compressed
        // moov payload, not the whole file.
        let ranges = [(0_u64, prefix), (start, header)];
        let step = parse_movie_metadata(&ranges, Some(total)).expect("step 2");
        let MetadataStep::Need {
            start: payload_start,
            end: payload_end,
        } = step
        else {
            panic!("expected a moov payload request, got {step:?}");
        };
        assert_eq!(payload_start, start + 8);
        assert_eq!(payload_end, total);
        let payload = &bytes[payload_start as usize..payload_end as usize];

        let ranges = [(0_u64, prefix), (start, header), (payload_start, payload)];
        let MetadataStep::Ready(movie) =
            parse_movie_metadata(&ranges, Some(total)).expect("step 3")
        else {
            panic!("expected parsed movie metadata");
        };
        assert_eq!(movie.duration_ms, 3066);
        assert_eq!(movie.video.width, 1080);
        assert!(movie.video.samples.len() > 10);
        assert!(movie.video.samples[0].offset >= 40);
    }

    #[test]
    fn keyframe_and_sample_end_helpers_cover_the_duration() {
        let (movie, _bytes) = open_movie(&fixture_path("testh264_3s.mp4")).expect("fixture");
        assert_eq!(movie.video_keyframe_index_at(0), 0);
        let later = movie.video_keyframe_index_at(1500);
        let expected = movie
            .video
            .samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.keyframe && movie.video_pts_ms(sample) <= 1500)
            .map(|(index, _)| index)
            .next_back()
            .unwrap_or(0);
        assert_eq!(later, expected);
        assert!(movie.video.samples[later].keyframe);
        assert!(movie.video_pts_ms(&movie.video.samples[later]) <= 1500);
        let mut max_end = 0;
        for sample in &movie.video.samples {
            max_end = max_end.max(movie.video_sample_end_ms(sample));
        }
        assert!(max_end >= movie.duration_ms.saturating_sub(100));
    }
}

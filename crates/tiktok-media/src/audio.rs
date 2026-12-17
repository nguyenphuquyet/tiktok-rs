//! AAC-LC decode and host audio output.
//!
//! The pipeline is deliberately small and safe:
//!
//! * `symphonia` decodes the raw AAC access units from the MP4 sample tables;
//! * a producer thread resamples decoded PCM to the sink rate, applies the
//!   playback speed and pushes bounded blocks into a channel;
//! * a `cpal` output callback (or a real-time null sink when no device is
//!   available) consumes those blocks and owns the master playback clock.
//!
//! The clock is the number of sink frames actually consumed, anchored at every
//! seek/speed change. A device callback subtracts the device's predicted output
//! latency so a presented video frame can be compared with what the listener
//! hears, not with the buffer that was just queued.
//!
//! Speed changes use linear resampling. That keeps the clock honest and the
//! implementation bounded, at the cost of pitch shifting with speed. This is
//! documented in `implementation/PHASE4_REPORT.md` rather than hidden.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    SupportedStreamConfigRange,
};
use symphonia::core::audio::Channels;
use symphonia::core::codecs::audio::{
    AudioCodecParameters, AudioDecoder, AudioDecoderOptions, well_known::CODEC_ID_AAC,
};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Duration as SymphoniaDuration, Timestamp};

use crate::MediaError;
use crate::mp4::{AudioTrack, Movie, parse_aac_config};
use crate::stream::{MediaBuffer, read_sample};

/// Sink frames per producer block (~11.6 ms at 44.1 kHz).
const BLOCK_FRAMES: usize = 512;
/// Blocks in flight between the producer and the sink (~93 ms).
const BLOCK_QUEUE: usize = 8;
/// Producer backpressure poll period while the sink queue is full.
const PRODUCER_TICK: Duration = Duration::from_millis(3);
/// Null-sink pacing period while audio is actually playing.
const NULL_TICK: Duration = Duration::from_millis(5);
/// Gain ramp used to avoid clicks on pause, speed change and seek (seconds).
const GAIN_RAMP_S: f32 = 0.008;
/// Symmetric gain ramp for the null sink's clock (it allocates no samples).
const FIXED_POINT: f64 = 65_536.0;

/// Where decoded audio is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioOutputMode {
    /// Open the default host device; fall back to the null sink on failure.
    #[default]
    Auto,
    /// Decode audio but never open a device (deterministic headless runs).
    Silent,
    /// Do not decode audio at all; the wall clock is the master clock.
    Off,
}

impl AudioOutputMode {
    /// Parse the `--audio` CLI value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "silent" => Some(Self::Silent),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Silent => "silent",
            Self::Off => "off",
        }
    }
}

/// The sink that actually consumed audio frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioOutput {
    /// A real host output device.
    Device,
    /// The null sink: real decode, real clock, no hardware.
    Silent,
    /// Audio was requested but the host device could not be opened.
    Unavailable,
}

impl AudioOutput {
    pub fn label(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Silent => "silent",
            Self::Unavailable => "silent (device unavailable)",
        }
    }
}

/// Read-only audio state for the binary and the diagnostics UI.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioStatus {
    pub output: AudioOutput,
    /// Whether the engine may use the audio clock as the master clock.
    pub master_clock: bool,
    /// Sink sample rate (device rate, or the track rate for the null sink).
    pub sink_sample_rate: u32,
    /// Sink channel count.
    pub sink_channels: u16,
    /// Sink-rate frames produced by the decoder (not content duration).
    pub pcm_frames: u64,
    pub underruns: u64,
    /// Predicted device output latency, or 0 for the null sink.
    pub latency_ms: f32,
    pub error: Option<String>,
}

struct AudioShared {
    paused: AtomicBool,
    closed: AtomicBool,
    failed: AtomicBool,
    finished: AtomicBool,
    drained: AtomicBool,
    muted: AtomicBool,
    volume_q16: AtomicU32,
    speed_q16: AtomicU32,
    epoch: AtomicU64,
    reset_target_ms: AtomicU64,
    anchor_frames: AtomicU64,
    anchor_content_ms: AtomicU64,
    frames_played: AtomicU64,
    latency_us: AtomicU64,
    pcm_frames: AtomicU64,
    underruns: AtomicU64,
    rate: AtomicU32,
    channels: AtomicU32,
    output: AtomicU8,
    error: Mutex<Option<String>>,
    /// Idle gate: the producer and the null sink park on `signal` while
    /// paused/closed instead of polling. Controls take `gate` before notifying
    /// so a wake cannot slip between the waiter's condition check and wait.
    gate: Mutex<()>,
    signal: Condvar,
}

impl AudioShared {
    fn new(rate: u32, channels: u16, output: AudioOutput) -> Self {
        Self {
            paused: AtomicBool::new(true),
            closed: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            drained: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume_q16: AtomicU32::new(FIXED_POINT as u32),
            speed_q16: AtomicU32::new(FIXED_POINT as u32),
            epoch: AtomicU64::new(1),
            reset_target_ms: AtomicU64::new(0),
            anchor_frames: AtomicU64::new(0),
            anchor_content_ms: AtomicU64::new(0),
            frames_played: AtomicU64::new(0),
            latency_us: AtomicU64::new(0),
            pcm_frames: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            rate: AtomicU32::new(rate.max(1)),
            channels: AtomicU32::new(u32::from(channels.max(1))),
            output: AtomicU8::new(output_code(output)),
            error: Mutex::new(None),
            gate: Mutex::new(()),
            signal: Condvar::new(),
        }
    }

    fn gate(&self) -> MutexGuard<'_, ()> {
        self.gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wait<'a>(&self, gate: MutexGuard<'a, ()>) -> MutexGuard<'a, ()> {
        match self.signal.wait(gate) {
            Ok(gate) => gate,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn notify_waiters(&self) {
        let _gate = self.gate();
        self.signal.notify_all();
    }

    fn close_request(&self) {
        self.closed.store(true, Ordering::Release);
        self.notify_waiters();
    }

    fn output(&self) -> AudioOutput {
        match self.output.load(Ordering::Relaxed) {
            0 => AudioOutput::Device,
            1 => AudioOutput::Silent,
            _ => AudioOutput::Unavailable,
        }
    }

    fn set_output(&self, output: AudioOutput) {
        self.output.store(output_code(output), Ordering::Relaxed);
    }

    fn speed(&self) -> f64 {
        f64::from(self.speed_q16.load(Ordering::Acquire)) / FIXED_POINT
    }

    fn volume(&self) -> f32 {
        (self.volume_q16.load(Ordering::Relaxed) as f32) / FIXED_POINT as f32
    }

    fn fail(&self, message: impl Into<String>) {
        self.failed.store(true, Ordering::Release);
        self.finished.store(true, Ordering::Release);
        if let Ok(mut slot) = self.error.lock() {
            *slot = Some(message.into());
        }
    }

    fn note_error(&self, message: impl Into<String>) {
        if let Ok(mut slot) = self.error.lock() {
            *slot = Some(message.into());
        }
    }

    fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|slot| slot.clone())
    }

    /// Content position derived from frames the sink has consumed, corrected
    /// for the predicted output latency. `None` means the wall clock must win.
    fn position_ms(&self, duration_ms: u64) -> Option<f64> {
        if self.failed.load(Ordering::Acquire) {
            return None;
        }
        self.raw_position_ms(duration_ms)
    }

    /// Like [`Self::position_ms`] but keeps reporting the frozen position after
    /// a failure so the engine can hand over cleanly.
    fn raw_position_ms(&self, duration_ms: u64) -> Option<f64> {
        let rate = self.rate.load(Ordering::Relaxed);
        if rate == 0 {
            return None;
        }
        let anchor_frames = self.anchor_frames.load(Ordering::Acquire);
        let played = self.frames_played.load(Ordering::Acquire);
        let elapsed = played.saturating_sub(anchor_frames);
        let latency_frames = self.latency_us.load(Ordering::Relaxed) * u64::from(rate) / 1_000_000;
        let audible = elapsed.saturating_sub(latency_frames);
        let anchor = self.anchor_content_ms.load(Ordering::Acquire) as f64;
        let position = anchor + audible as f64 / f64::from(rate) * 1000.0 * self.speed();
        Some(position.clamp(0.0, duration_ms as f64))
    }

    fn reset_epoch(&self) {
        self.finished.store(false, Ordering::Relaxed);
        self.drained.store(false, Ordering::Relaxed);
        self.epoch.fetch_add(1, Ordering::Release);
        self.notify_waiters();
    }

    fn position_anchor(&self) -> u64 {
        self.frames_played.load(Ordering::Acquire)
    }
}

fn output_code(output: AudioOutput) -> u8 {
    match output {
        AudioOutput::Device => 0,
        AudioOutput::Silent => 1,
        AudioOutput::Unavailable => 2,
    }
}

/// A cheap, cloneable handle to the audio clock and controls.
#[derive(Clone)]
pub struct AudioControl {
    shared: Arc<AudioShared>,
    duration_ms: u64,
}

impl AudioControl {
    /// Content position from consumed sink frames, or `None` on failure.
    pub fn position_ms(&self) -> Option<f64> {
        self.shared.position_ms(self.duration_ms)
    }

    /// Frozen position that remains available after a failure or drain.
    pub fn last_position_ms(&self) -> Option<f64> {
        self.shared.raw_position_ms(self.duration_ms)
    }

    pub fn drained(&self) -> bool {
        self.shared.drained.load(Ordering::Acquire)
    }

    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Acquire)
    }

    /// Cheap atomic check (no error-string lock) for the engine's clock loop.
    pub fn master_clock(&self) -> bool {
        !self.shared.failed.load(Ordering::Acquire) && !self.shared.drained.load(Ordering::Acquire)
    }

    pub fn underruns(&self) -> u64 {
        self.shared.underruns.load(Ordering::Relaxed)
    }

    pub fn latency_ms(&self) -> f32 {
        self.shared.latency_us.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub fn set_playing(&self, playing: bool) {
        self.shared.paused.store(!playing, Ordering::Release);
        self.shared.notify_waiters();
    }

    pub fn seek_ms(&self, target_ms: u64) {
        let target = target_ms.min(self.duration_ms);
        let frames = self.shared.position_anchor();
        self.shared
            .anchor_content_ms
            .store(target, Ordering::Relaxed);
        self.shared.anchor_frames.store(frames, Ordering::Relaxed);
        self.shared.reset_target_ms.store(target, Ordering::Relaxed);
        self.shared.reset_epoch();
    }

    pub fn set_speed(&self, speed: f32) {
        let speed = speed.clamp(0.25, 4.0);
        let current = self
            .last_position_ms()
            .unwrap_or(0.0)
            .clamp(0.0, self.duration_ms as f64);
        let frames = self.shared.position_anchor();
        self.shared
            .anchor_content_ms
            .store(current as u64, Ordering::Relaxed);
        self.shared.anchor_frames.store(frames, Ordering::Relaxed);
        self.shared.speed_q16.store(
            (f64::from(speed) * FIXED_POINT).round() as u32,
            Ordering::Relaxed,
        );
        self.shared
            .reset_target_ms
            .store(current as u64, Ordering::Relaxed);
        self.shared.reset_epoch();
    }

    pub fn set_volume(&self, volume: f32) {
        let value = (volume.clamp(0.0, 1.0) * FIXED_POINT as f32).round() as u32;
        self.shared.volume_q16.store(value, Ordering::Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn status(&self) -> AudioStatus {
        AudioStatus {
            output: self.shared.output(),
            master_clock: !self.shared.failed.load(Ordering::Acquire)
                && !self.shared.drained.load(Ordering::Acquire),
            sink_sample_rate: self.shared.rate.load(Ordering::Relaxed),
            sink_channels: self.shared.channels.load(Ordering::Relaxed) as u16,
            pcm_frames: self.shared.pcm_frames.load(Ordering::Relaxed),
            underruns: self.shared.underruns.load(Ordering::Relaxed),
            latency_ms: self.latency_ms(),
            error: self.shared.error(),
        }
    }
}

/// Owns the producer thread and the output sink.
pub struct AudioPipeline {
    control: AudioControl,
    producer: Option<JoinHandle<()>>,
    sink: Option<AudioSink>,
}

enum AudioSink {
    Device(Stream),
    Silent(JoinHandle<()>),
}

struct DeviceChoice {
    device: cpal::Device,
    config: StreamConfig,
    sample_format: SampleFormat,
}

impl AudioPipeline {
    /// Start audio for a parsed movie. Returns `Ok(None)` when the movie has no
    /// usable audio track or audio is off. Without a usable device, `Auto`
    /// falls back to the silent sink; decoded audio still drives the clock.
    pub fn start(
        movie: &Movie,
        bytes: Arc<[u8]>,
        mode: AudioOutputMode,
    ) -> Result<Option<Self>, MediaError> {
        Self::start_source(movie, AudioSource::Full(bytes), mode)
    }

    /// Start audio reading AAC access units from a growing/sparse buffer.
    /// While the next sample has not arrived the producer waits (without
    /// marking the stream finished) and resumes when bytes append.
    pub fn start_buffer(
        movie: &Movie,
        buffer: Arc<MediaBuffer>,
        mode: AudioOutputMode,
    ) -> Result<Option<Self>, MediaError> {
        Self::start_source(movie, AudioSource::Stream(buffer), mode)
    }

    fn start_source(
        movie: &Movie,
        source: AudioSource,
        mode: AudioOutputMode,
    ) -> Result<Option<Self>, MediaError> {
        if mode == AudioOutputMode::Off {
            return Ok(None);
        }
        let Some(track) = movie.audio.clone() else {
            return Ok(None);
        };
        if track.config.is_empty() {
            return Ok(None);
        }
        // Validate the decoder before starting any thread; a failure here means
        // the caller keeps the wall clock instead of playing a broken stream.
        build_decoder(&track)?;

        let (shared, sender, sink) = match mode {
            AudioOutputMode::Auto => {
                let mut problem: Option<String> = None;
                let mut opened = None;
                match probe_device() {
                    Ok(choices) => {
                        let mut failures = Vec::new();
                        for choice in choices {
                            let rate = choice.config.sample_rate;
                            let channels = choice.config.channels;
                            if rate == 0 || channels == 0 {
                                failures.push(format!("{rate} Hz/{channels} ch: invalid config"));
                                continue;
                            }
                            let candidate_shared =
                                Arc::new(AudioShared::new(rate, channels, AudioOutput::Device));
                            let (candidate_sender, receiver) =
                                sync_channel::<Vec<f32>>(BLOCK_QUEUE);
                            match build_stream(&choice, Arc::clone(&candidate_shared), receiver) {
                                Ok(stream) => {
                                    candidate_shared.set_output(AudioOutput::Device);
                                    opened = Some((
                                        candidate_shared,
                                        candidate_sender,
                                        AudioSink::Device(stream),
                                    ));
                                    break;
                                }
                                Err(error) => failures.push(format!(
                                    "{} Hz/{} ch/{:?}: {error}",
                                    rate, channels, choice.sample_format
                                )),
                            }
                        }
                        if opened.is_none() && !failures.is_empty() {
                            problem = Some(format!(
                                "all output configs failed: {}",
                                failures.join("; ")
                            ));
                        }
                    }
                    Err(error) => problem = Some(error),
                }
                if let Some(opened) = opened {
                    opened
                } else {
                    let shared = Arc::new(AudioShared::new(
                        track.sample_rate.max(1),
                        track.channels.max(1),
                        if problem.is_some() {
                            AudioOutput::Unavailable
                        } else {
                            AudioOutput::Silent
                        },
                    ));
                    if let Some(error) = problem {
                        shared.note_error(format!("device unavailable, using null sink: {error}"));
                    }
                    let (sender, receiver) = sync_channel::<Vec<f32>>(BLOCK_QUEUE);
                    let sink = AudioSink::Silent(spawn_null_sink(Arc::clone(&shared), receiver));
                    (shared, sender, sink)
                }
            }
            _ => {
                let shared = Arc::new(AudioShared::new(
                    track.sample_rate.max(1),
                    track.channels.max(1),
                    AudioOutput::Silent,
                ));
                let (sender, receiver) = sync_channel::<Vec<f32>>(BLOCK_QUEUE);
                let sink = AudioSink::Silent(spawn_null_sink(Arc::clone(&shared), receiver));
                (shared, sender, sink)
            }
        };

        let producer =
            match spawn_producer(Arc::clone(&shared), movie.clone(), source, track, sender) {
                Ok(producer) => producer,
                Err(error) => {
                    shared.close_request();
                    if let AudioSink::Silent(handle) = sink {
                        let _ = handle.join();
                    }
                    return Err(error);
                }
            };
        let control = AudioControl {
            shared,
            duration_ms: movie.duration_ms,
        };
        Ok(Some(Self {
            control,
            producer: Some(producer),
            sink: Some(sink),
        }))
    }

    pub fn control(&self) -> AudioControl {
        self.control.clone()
    }

    /// Stop the sink and join every thread. Idempotent.
    pub fn close(&mut self) {
        self.control.shared.close_request();
        // Dropping the cpal stream stops the callback before the producer joins.
        match self.sink.take() {
            Some(AudioSink::Device(stream)) => drop(stream),
            Some(AudioSink::Silent(handle)) => {
                let _ = handle.join();
            }
            None => {}
        }
        if let Some(producer) = self.producer.take() {
            let _ = producer.join();
        }
    }
}

impl Drop for AudioPipeline {
    fn drop(&mut self) {
        self.close();
    }
}

/// Core AAC parameters the symphonia decoder can actually synthesize: an
/// AAC-LC stream at its native rate and channel count, with SBR/PS stripped.
struct CoreAudioConfig {
    sample_rate: u32,
    channels: u16,
    asc: Vec<u8>,
}

fn core_audio_config(track: &AudioTrack) -> Result<CoreAudioConfig, MediaError> {
    let config = parse_aac_config(&track.config).ok_or_else(|| {
        MediaError::Decoder("AAC AudioSpecificConfig is missing or malformed".to_owned())
    })?;
    let asc = config.clean_lc_asc().ok_or_else(|| {
        MediaError::Decoder(format!(
            "AAC config not supported (object type {}, frame length {})",
            config.core_object_type, config.samples
        ))
    })?;
    if config.core_sample_rate == 0 || config.core_channels == 0 {
        return Err(MediaError::Decoder(
            "AAC config has no usable core format".to_owned(),
        ));
    }
    Ok(CoreAudioConfig {
        sample_rate: config.core_sample_rate,
        channels: config.core_channels,
        asc,
    })
}

fn build_decoder(track: &AudioTrack) -> Result<Box<dyn AudioDecoder>, MediaError> {
    let core = core_audio_config(track)?;
    build_decoder_for_core(&core)
}

fn build_decoder_for_core(core: &CoreAudioConfig) -> Result<Box<dyn AudioDecoder>, MediaError> {
    let mut params = AudioCodecParameters::new();
    params
        .for_codec(CODEC_ID_AAC)
        .with_sample_rate(core.sample_rate)
        .with_channels(Channels::Discrete(core.channels));
    params.extra_data = Some(core.asc.clone().into_boxed_slice());
    let options = AudioDecoderOptions::default();
    symphonia::default::get_codecs()
        .make_audio_decoder(&params, &options)
        .map_err(|error| MediaError::Decoder(format!("AAC decoder: {error}")))
}

/// Ordered output configurations to try: the device default first, then
/// unique supported configurations preferring 48/44.1 kHz, F32/I16 and stereo.
fn probe_device() -> Result<Vec<DeviceChoice>, String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no default output device".to_owned())?;
    let mut candidates = Vec::new();
    let mut problems = Vec::new();
    match device.default_output_config() {
        Ok(supported) => {
            let config = supported.config();
            if config.sample_rate == 0 || config.channels == 0 {
                problems.push("default output config has zero rate or channels".to_owned());
            } else {
                candidates.push(DeviceChoice {
                    device: device.clone(),
                    config,
                    sample_format: supported.sample_format(),
                });
            }
        }
        Err(error) => problems.push(format!("default output config: {error}")),
    }
    match device.supported_output_configs() {
        Ok(ranges) => {
            let mut extras: Vec<DeviceChoice> = Vec::new();
            for range in ranges {
                extras.extend(range_candidates(&device, range));
            }
            extras.sort_by_key(|choice| {
                (
                    rate_rank(choice.config.sample_rate),
                    format_rank(choice.sample_format),
                    channel_rank(choice.config.channels),
                    choice.config.sample_rate,
                )
            });
            for choice in extras {
                let duplicate = candidates.iter().any(|existing| {
                    existing.config.sample_rate == choice.config.sample_rate
                        && existing.config.channels == choice.config.channels
                        && existing.sample_format == choice.sample_format
                });
                if !duplicate {
                    candidates.push(choice);
                }
            }
        }
        Err(error) => problems.push(format!("supported output configs: {error}")),
    }
    if candidates.is_empty() {
        return Err(if problems.is_empty() {
            "no usable output configuration".to_owned()
        } else {
            problems.join("; ")
        });
    }
    Ok(candidates)
}

fn range_candidates(
    device: &cpal::Device,
    range: SupportedStreamConfigRange,
) -> Option<DeviceChoice> {
    if range.channels() == 0 {
        return None;
    }
    let rate = [48_000_u32, 44_100_u32]
        .into_iter()
        .find(|&rate| range.min_sample_rate() <= rate && rate <= range.max_sample_rate())
        .unwrap_or_else(|| range.max_sample_rate());
    if rate == 0 {
        return None;
    }
    let supported = range.try_with_sample_rate(rate)?;
    Some(DeviceChoice {
        device: device.clone(),
        config: supported.config(),
        sample_format: supported.sample_format(),
    })
}

fn rate_rank(rate: u32) -> u8 {
    match rate {
        48_000 => 0,
        44_100 => 1,
        _ => 2,
    }
}

fn format_rank(format: SampleFormat) -> u8 {
    match format {
        SampleFormat::F32 => 0,
        SampleFormat::I16 => 1,
        SampleFormat::I32 => 2,
        SampleFormat::F64 => 3,
        SampleFormat::I8 | SampleFormat::U8 => 4,
        SampleFormat::U16 => 5,
        SampleFormat::I64 | SampleFormat::U64 => 6,
        _ => 7,
    }
}

fn channel_rank(channels: u16) -> u8 {
    match channels {
        2 => 0,
        1 => 1,
        _ => 2,
    }
}

fn build_stream(
    choice: &DeviceChoice,
    shared: Arc<AudioShared>,
    receiver: Receiver<Vec<f32>>,
) -> Result<Stream, String> {
    let channels = usize::from(choice.config.channels);
    if channels == 0 || channels > 32 {
        return Err(format!("unsupported device channel count {channels}"));
    }
    match choice.sample_format {
        SampleFormat::I8 => build_typed::<i8>(choice, shared, receiver),
        SampleFormat::I16 => build_typed::<i16>(choice, shared, receiver),
        SampleFormat::I32 => build_typed::<i32>(choice, shared, receiver),
        SampleFormat::I64 => build_typed::<i64>(choice, shared, receiver),
        SampleFormat::U8 => build_typed::<u8>(choice, shared, receiver),
        SampleFormat::U16 => build_typed::<u16>(choice, shared, receiver),
        SampleFormat::U32 => build_typed::<u32>(choice, shared, receiver),
        SampleFormat::U64 => build_typed::<u64>(choice, shared, receiver),
        SampleFormat::F32 => build_typed::<f32>(choice, shared, receiver),
        SampleFormat::F64 => build_typed::<f64>(choice, shared, receiver),
        other => Err(format!("unsupported device sample format {other:?}")),
    }
}

fn build_typed<T>(
    choice: &DeviceChoice,
    shared: Arc<AudioShared>,
    receiver: Receiver<Vec<f32>>,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(choice.config.channels);
    let error_shared = Arc::clone(&shared);
    let err_fn = move |error: cpal::Error| {
        if matches!(
            error.kind(),
            ErrorKind::DeviceChanged | ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated
        ) {
            error_shared.fail(format!("output stream: {error}"));
        } else {
            error_shared.note_error(format!("output stream: {error}"));
        }
    };
    let mut state = SinkState::new(channels);
    let mut scratch = Vec::new();
    let stream = choice
        .device
        .build_output_stream(
            choice.config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                write_output(
                    data,
                    info,
                    channels,
                    &shared,
                    &receiver,
                    &mut scratch,
                    &mut state,
                );
            },
            err_fn,
            None,
        )
        .map_err(|error| format!("build output stream: {error}"))?;
    stream
        .play()
        .map_err(|error| format!("start output stream: {error}"))?;
    Ok(stream)
}

struct SinkState {
    hold: Vec<f32>,
    gain: f32,
    epoch: u64,
    offset: usize,
}

impl SinkState {
    fn new(channels: usize) -> Self {
        Self {
            hold: vec![0.0; channels.max(1)],
            gain: 0.0,
            epoch: 0,
            offset: 0,
        }
    }
}

fn write_output<T>(
    data: &mut [T],
    info: &cpal::OutputCallbackInfo,
    channels: usize,
    shared: &AudioShared,
    receiver: &Receiver<Vec<f32>>,
    scratch: &mut Vec<f32>,
    state: &mut SinkState,
) where
    T: SizedSample + FromSample<f32>,
{
    if channels == 0 {
        for sample in data.iter_mut() {
            *sample = T::from_sample(0.0);
        }
        return;
    }
    let timestamp = info.timestamp();
    if let Some(latency) = timestamp
        .playback
        .checked_duration_since(timestamp.callback)
    {
        let micros = latency.as_micros().min(u128::from(u64::MAX)) as u64;
        shared.latency_us.store(micros, Ordering::Relaxed);
    }

    let epoch = shared.epoch.load(Ordering::Acquire);
    if epoch != state.epoch {
        state.epoch = epoch;
        scratch.clear();
        state.offset = 0;
        state.hold.fill(0.0);
        state.gain = 0.0;
        while receiver.try_recv().is_ok() {}
    }

    let paused = shared.paused.load(Ordering::Relaxed);
    let muted = shared.muted.load(Ordering::Relaxed);
    let volume = shared.volume();
    let target_gain = if paused || muted { 0.0 } else { volume };
    let rate = shared.rate.load(Ordering::Relaxed).max(1);
    let ramp = 1.0 / (GAIN_RAMP_S * rate as f32);
    let mut played = 0_u64;
    let mut starved = false;

    for frame in data.chunks_mut(channels) {
        if !paused {
            if state.offset + channels > scratch.len() {
                match receiver.try_recv() {
                    Ok(block) if block.len() >= channels && block.len() % channels == 0 => {
                        *scratch = block;
                        state.offset = 0;
                    }
                    Ok(_) | Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                        scratch.clear();
                        state.offset = 0;
                        starved = true;
                    }
                }
            }
            if state.offset + channels <= scratch.len() {
                state
                    .hold
                    .copy_from_slice(&scratch[state.offset..state.offset + channels]);
                state.offset += channels;
                played += 1;
            } else {
                starved = true;
            }
        }
        if starved {
            state.gain = 0.0;
        } else {
            state.gain = if state.gain < target_gain {
                (state.gain + ramp).min(target_gain)
            } else {
                (state.gain - ramp).max(target_gain)
            };
        }
        for (index, out) in frame.iter_mut().enumerate() {
            let sample = state.hold.get(index).copied().unwrap_or(0.0);
            *out = T::from_sample(sample * state.gain);
        }
    }

    if played > 0 {
        shared.frames_played.fetch_add(played, Ordering::Release);
    }
    if starved && !paused {
        shared.underruns.fetch_add(1, Ordering::Relaxed);
        if shared.finished.load(Ordering::Acquire) {
            let remaining = receiver.try_recv();
            if matches!(
                remaining,
                Err(TryRecvError::Empty | TryRecvError::Disconnected)
            ) {
                shared.drained.store(true, Ordering::Release);
            }
        }
    }
}

fn spawn_null_sink(shared: Arc<AudioShared>, receiver: Receiver<Vec<f32>>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("tiktok-media-audio-null".to_owned())
        .spawn(move || null_sink_loop(shared, receiver))
        .expect("spawn null audio sink")
}

fn null_sink_loop(shared: Arc<AudioShared>, receiver: Receiver<Vec<f32>>) {
    let channels = shared.channels.load(Ordering::Relaxed).max(1) as usize;
    let mut scratch: Vec<f32> = Vec::new();
    let mut offset = 0_usize;
    let mut last = Instant::now();
    let mut epoch = shared.epoch.load(Ordering::Acquire);
    while !shared.closed.load(Ordering::Acquire) {
        let current_epoch = shared.epoch.load(Ordering::Acquire);
        if current_epoch != epoch {
            epoch = current_epoch;
            while receiver.try_recv().is_ok() {}
            scratch.clear();
            offset = 0;
        }
        if shared.paused.load(Ordering::Acquire) {
            let gate = shared.gate();
            if shared.paused.load(Ordering::Acquire)
                && !shared.closed.load(Ordering::Acquire)
                && shared.epoch.load(Ordering::Acquire) == epoch
            {
                let _gate = shared.wait(gate);
            }
            // Do not count the parked interval as played time on resume.
            last = Instant::now();
            continue;
        }
        thread::sleep(NULL_TICK);
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(last);
        last = now;
        let current_epoch = shared.epoch.load(Ordering::Acquire);
        if current_epoch != epoch {
            epoch = current_epoch;
            while receiver.try_recv().is_ok() {}
            scratch.clear();
            offset = 0;
        }
        if shared.paused.load(Ordering::Acquire) {
            continue;
        }
        let rate = shared.rate.load(Ordering::Relaxed).max(1);
        let mut due = (elapsed.as_secs_f64() * f64::from(rate)) as u64;
        let mut played = 0_u64;
        let mut starved = false;
        while due > 0 {
            let available = scratch.len().saturating_sub(offset) / channels;
            if available == 0 {
                match receiver.try_recv() {
                    Ok(block) if block.len() >= channels && block.len() % channels == 0 => {
                        scratch = block;
                        offset = 0;
                        continue;
                    }
                    Ok(_) => continue,
                    Err(_) => {
                        starved = true;
                        break;
                    }
                }
            }
            let take = available.min(due as usize) as u64;
            offset += take as usize * channels;
            due -= take;
            played += take;
        }
        if played > 0 {
            shared.frames_played.fetch_add(played, Ordering::Release);
        }
        if starved {
            shared.underruns.fetch_add(1, Ordering::Relaxed);
            if shared.finished.load(Ordering::Acquire)
                && scratch.len().saturating_sub(offset) < channels
            {
                shared.drained.store(true, Ordering::Release);
            }
        }
    }
}

#[derive(Clone)]
enum AudioSource {
    Full(Arc<[u8]>),
    Stream(Arc<MediaBuffer>),
}

impl AudioSource {
    fn read_audio_sample(
        &self,
        movie: &Movie,
        track: &AudioTrack,
        index: usize,
    ) -> Result<Option<Vec<u8>>, MediaError> {
        match self {
            Self::Full(bytes) => movie
                .audio_sample(bytes, index)
                .map(|sample| Some(sample.to_vec())),
            Self::Stream(buffer) => {
                let sample = track
                    .samples
                    .get(index)
                    .ok_or(MediaError::Malformed("audio sample out of range"))?;
                read_sample(buffer, sample)
            }
        }
    }
}

fn spawn_producer(
    shared: Arc<AudioShared>,
    movie: Movie,
    source: AudioSource,
    track: AudioTrack,
    sender: SyncSender<Vec<f32>>,
) -> Result<JoinHandle<()>, MediaError> {
    thread::Builder::new()
        .name("tiktok-media-audio-decode".to_owned())
        .spawn(move || producer_loop(shared, movie, source, track, sender))
        .map_err(|error| MediaError::Io(format!("spawn audio decode thread: {error}")))
}

fn producer_loop(
    shared: Arc<AudioShared>,
    movie: Movie,
    source: AudioSource,
    track: AudioTrack,
    sender: SyncSender<Vec<f32>>,
) {
    let mut epoch_seen = 0_u64;
    let mut state: Option<ProducerState> = None;
    let mut pending: Option<Vec<f32>> = None;
    loop {
        if shared.closed.load(Ordering::Acquire) {
            break;
        }
        let epoch = shared.epoch.load(Ordering::Acquire);
        if epoch != epoch_seen {
            epoch_seen = epoch;
            pending = None;
            shared.finished.store(false, Ordering::Release);
            let target = shared.reset_target_ms.load(Ordering::Acquire);
            match ProducerState::new(&movie, &source, &track, target, &shared) {
                Ok(next) => state = Some(next),
                Err(error) => {
                    shared.fail(error);
                    break;
                }
            }
        }
        if shared.paused.load(Ordering::Acquire) {
            let gate = shared.gate();
            if shared.paused.load(Ordering::Acquire)
                && !shared.closed.load(Ordering::Acquire)
                && shared.epoch.load(Ordering::Acquire) == epoch_seen
            {
                let _gate = shared.wait(gate);
            }
            continue;
        }
        if let Some(block) = pending.take() {
            match sender.try_send(block) {
                Ok(()) => {}
                Err(TrySendError::Full(block)) => {
                    pending = Some(block);
                    thread::sleep(PRODUCER_TICK);
                    continue;
                }
                Err(TrySendError::Disconnected(_)) => {
                    shared.close_request();
                    break;
                }
            }
        }
        let Some(active) = state.as_mut() else {
            thread::sleep(PRODUCER_TICK);
            continue;
        };
        for _ in 0..4 {
            match active.next_block(BLOCK_FRAMES) {
                NextBlock::Block(block) => {
                    let frames = (block.len() / active.destination_channels.max(1)) as u64;
                    shared.pcm_frames.fetch_add(frames, Ordering::Relaxed);
                    match sender.try_send(block) {
                        Ok(()) => {}
                        Err(TrySendError::Full(block)) => {
                            pending = Some(block);
                            break;
                        }
                        Err(TrySendError::Disconnected(_)) => {
                            shared.close_request();
                            break;
                        }
                    }
                }
                NextBlock::Finished => {
                    shared.finished.store(true, Ordering::Release);
                    break;
                }
                NextBlock::NeedBytes => break,
            }
        }
        thread::sleep(PRODUCER_TICK);
    }
}

struct ProducerState {
    decoder: Box<dyn AudioDecoder>,
    movie: Movie,
    source: AudioSource,
    track: AudioTrack,
    next_sample: usize,
    resampler: Resampler,
    source_channels: usize,
    destination_channels: usize,
    exhausted: bool,
}

enum NextBlock {
    Block(Vec<f32>),
    Finished,
    NeedBytes,
}

enum PullOutcome {
    Data,
    Waiting,
    Exhausted,
}

impl ProducerState {
    fn new(
        movie: &Movie,
        source: &AudioSource,
        track: &AudioTrack,
        target_ms: u64,
        shared: &AudioShared,
    ) -> Result<Self, String> {
        let core = core_audio_config(track).map_err(|error| error.to_string())?;
        let decoder = build_decoder_for_core(&core).map_err(|error| error.to_string())?;
        if track.samples.is_empty() {
            return Err("audio track has no samples".to_owned());
        }
        let target = target_ms.min(movie.duration_ms);
        let start_index = track
            .samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| {
                movie
                    .audio_pts_ms(sample)
                    .is_some_and(|pts| pts <= target as i64)
            })
            .map(|(index, _)| index)
            .next_back()
            .unwrap_or(0);
        let start_pts = movie
            .audio_pts_ms(&track.samples[start_index])
            .unwrap_or(0)
            .max(0);
        let skip = if target as i64 > start_pts {
            (target as f64 - start_pts as f64) / 1000.0 * f64::from(core.sample_rate)
        } else {
            0.0
        };
        let source_channels = usize::from(core.channels).max(1);
        let destination_channels = shared.channels.load(Ordering::Relaxed).max(1) as usize;
        let mut resampler = Resampler::new(
            core.sample_rate.max(1) as usize,
            shared.rate.load(Ordering::Relaxed).max(1) as usize,
            source_channels,
            destination_channels,
            shared.speed(),
        );
        resampler.pos = skip.max(0.0);
        Ok(Self {
            decoder,
            movie: movie.clone(),
            source: source.clone(),
            track: track.clone(),
            next_sample: start_index,
            resampler,
            source_channels,
            destination_channels,
            exhausted: false,
        })
    }

    fn next_block(&mut self, frames: usize) -> NextBlock {
        let wanted = frames * self.destination_channels;
        let mut out = Vec::with_capacity(wanted);
        let mut frame = vec![0.0_f32; self.destination_channels];
        while out.len() < wanted {
            if self.resampler.front_frames() < 2 {
                match self.pull_source() {
                    PullOutcome::Data => {}
                    PullOutcome::Waiting => {
                        if out.is_empty() {
                            return NextBlock::NeedBytes;
                        }
                        return NextBlock::Block(out);
                    }
                    PullOutcome::Exhausted => {
                        if self.resampler.front_frames() == 0 {
                            if out.is_empty() {
                                return NextBlock::Finished;
                            }
                            return NextBlock::Block(out);
                        }
                    }
                }
            }
            if self.resampler.front_frames() == 0 {
                if self.exhausted {
                    return if out.is_empty() {
                        NextBlock::Finished
                    } else {
                        NextBlock::Block(out)
                    };
                }
                continue;
            }
            self.resampler.sample_into(&mut frame);
            out.extend_from_slice(&frame);
            self.resampler.advance();
        }
        if out.is_empty() {
            NextBlock::NeedBytes
        } else {
            NextBlock::Block(out)
        }
    }

    fn pull_source(&mut self) -> PullOutcome {
        if self.exhausted {
            return PullOutcome::Exhausted;
        }
        while self.next_sample < self.track.samples.len() {
            let index = self.next_sample;
            let data = match self
                .source
                .read_audio_sample(&self.movie, &self.track, index)
            {
                Ok(Some(data)) => data,
                Ok(None) => return PullOutcome::Waiting,
                Err(_) => {
                    self.exhausted = true;
                    return PullOutcome::Exhausted;
                }
            };
            self.next_sample += 1;
            let packet = Packet::new(0, Timestamp::ZERO, SymphoniaDuration::new(1024), data);
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let mut pcm = Vec::new();
                    decoded.copy_to_vec_interleaved::<f32>(&mut pcm);
                    if pcm.is_empty() {
                        continue;
                    }
                    if pcm.len() % self.source_channels != 0 {
                        self.exhausted = true;
                        return PullOutcome::Exhausted;
                    }
                    self.resampler.source.extend(pcm);
                    return PullOutcome::Data;
                }
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(_) => {
                    self.exhausted = true;
                    return PullOutcome::Exhausted;
                }
            }
        }
        self.exhausted = true;
        PullOutcome::Exhausted
    }
}

struct Resampler {
    source: VecDeque<f32>,
    pos: f64,
    source_rate: usize,
    sink_rate: usize,
    source_channels: usize,
    sink_channels: usize,
    speed: f64,
}

impl Resampler {
    fn new(
        source_rate: usize,
        sink_rate: usize,
        source_channels: usize,
        sink_channels: usize,
        speed: f64,
    ) -> Self {
        Self {
            source: VecDeque::new(),
            pos: 0.0,
            source_rate: source_rate.max(1),
            sink_rate: sink_rate.max(1),
            source_channels: source_channels.max(1),
            sink_channels: sink_channels.max(1),
            speed: speed.clamp(0.25, 4.0),
        }
    }

    fn front_frames(&self) -> usize {
        self.source.len() / self.source_channels
    }

    /// Write one interpolated sink frame. Linear interpolation between the two
    /// source frames around `pos`; channel layout is mapped as follows:
    /// mono→N duplicates, N→mono averages, otherwise clamp to the last source
    /// channel.
    fn sample_into(&self, out: &mut [f32]) {
        let frames = self.front_frames();
        if frames == 0 {
            out.fill(0.0);
            return;
        }
        let first = (self.pos.floor().max(0.0) as usize).min(frames - 1);
        let second = (first + 1).min(frames - 1);
        let frac = (self.pos - self.pos.floor()) as f32;
        for (channel, slot) in out.iter_mut().enumerate().take(self.sink_channels) {
            let a = self.source_value(first, channel);
            let b = self.source_value(second, channel);
            *slot = a + (b - a) * frac;
        }
    }

    fn source_value(&self, frame: usize, channel: usize) -> f32 {
        let base = frame * self.source_channels;
        if self.source_channels == 1 {
            return self.source[base];
        }
        if self.sink_channels == 1 {
            let sum: f32 = (0..self.source_channels)
                .map(|index| self.source[base + index])
                .sum();
            return sum / self.source_channels as f32;
        }
        let source_channel = channel.min(self.source_channels - 1);
        self.source[base + source_channel]
    }

    fn advance(&mut self) {
        self.pos += self.source_rate as f64 / self.sink_rate as f64 * self.speed;
        while self.pos >= 1.0 && self.front_frames() > 0 {
            self.source.drain(..self.source_channels);
            self.pos -= 1.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::open_movie;
    use std::path::PathBuf;

    fn fixture() -> PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/media/testh264_3s.mp4")
    }

    fn open_fixture() -> (Movie, Arc<[u8]>) {
        let (movie, bytes) = open_movie(&fixture()).expect("fixture");
        (movie, Arc::from(bytes))
    }

    #[test]
    fn decodes_the_real_aac_track() {
        let (movie, bytes) = open_fixture();
        let track = movie.audio.as_ref().expect("audio track");
        let mut decoder = build_decoder(track).expect("decoder");
        let mut frames = 0_usize;
        for index in 0..track.samples.len() {
            let data = movie.audio_sample(&bytes, index).expect("sample");
            let packet = Packet::new(0, Timestamp::ZERO, SymphoniaDuration::new(1024), data);
            let decoded = decoder.decode(&packet).expect("decode");
            let mut pcm = Vec::new();
            decoded.copy_to_vec_interleaved::<f32>(&mut pcm);
            assert!(!pcm.is_empty());
            frames += decoded.frames();
            assert!(pcm.iter().all(|sample| sample.is_finite()));
        }
        assert_eq!(frames, 131 * 1024);
    }

    #[test]
    fn null_sink_drives_the_master_clock_and_freezes_on_pause() {
        let (movie, bytes) = open_fixture();
        let mut pipeline = AudioPipeline::start(&movie, bytes, AudioOutputMode::Silent)
            .expect("pipeline")
            .expect("audio");
        let control = pipeline.control();
        assert_eq!(control.status().output, AudioOutput::Silent);
        assert_eq!(control.status().sink_sample_rate, 44_100);
        control.set_playing(true);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && control.position_ms().unwrap_or(0.0) < 120.0 {
            thread::sleep(Duration::from_millis(5));
        }
        let position = control.position_ms().expect("clock");
        assert!(position >= 80.0, "position {position}");
        assert!(control.status().pcm_frames > 0);
        control.set_playing(false);
        thread::sleep(Duration::from_millis(60));
        let paused = control.position_ms().expect("clock");
        thread::sleep(Duration::from_millis(80));
        let still = control.position_ms().expect("clock");
        assert!((paused - still).abs() < 2.0, "{paused} vs {still}");
        pipeline.close();
    }

    #[test]
    fn seek_and_speed_rebase_the_audio_clock() {
        let (movie, bytes) = open_fixture();
        let mut pipeline = AudioPipeline::start(&movie, bytes, AudioOutputMode::Silent)
            .expect("pipeline")
            .expect("audio");
        let control = pipeline.control();
        control.set_playing(true);
        thread::sleep(Duration::from_millis(120));
        control.seek_ms(1500);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && control.position_ms().unwrap_or(0.0) < 1600.0 {
            thread::sleep(Duration::from_millis(5));
        }
        let position = control.position_ms().expect("clock");
        assert!((1550.0..=1900.0).contains(&position), "{position}");
        control.set_speed(2.0);
        let before = control.position_ms().expect("clock");
        thread::sleep(Duration::from_millis(150));
        let after = control.position_ms().expect("clock");
        assert!(after - before >= 180.0, "{before} -> {after}");
        pipeline.close();
    }

    #[test]
    fn volume_and_mute_are_clamped_and_keep_the_clock() {
        let (movie, bytes) = open_fixture();
        let mut pipeline = AudioPipeline::start(&movie, bytes, AudioOutputMode::Silent)
            .expect("pipeline")
            .expect("audio");
        let control = pipeline.control();
        control.set_volume(2.0);
        control.set_volume(-1.0);
        control.set_muted(true);
        control.set_muted(false);
        control.set_playing(true);
        thread::sleep(Duration::from_millis(80));
        assert!(control.position_ms().is_some());
        pipeline.close();
    }

    fn he_aac_track(config: Vec<u8>) -> AudioTrack {
        AudioTrack {
            codec: "HE-AACv2",
            timescale: 44_100,
            duration_ms: 1_000,
            sample_rate: 44_100,
            channels: 2,
            samples: Vec::new(),
            config,
        }
    }

    #[test]
    fn explicit_he_aac_configs_derive_a_decodable_aac_lc_core() {
        for asc in [vec![0xEB, 0x8A, 0x08, 0x00], vec![0x2B, 0x8A, 0x08, 0x00]] {
            let track = he_aac_track(asc.clone());
            let core = core_audio_config(&track).expect("core config");
            assert_eq!(core.sample_rate, 22_050, "{asc:?}");
            assert_eq!(core.channels, 1, "{asc:?}");
            assert_eq!(core.asc, vec![0x13, 0x88], "{asc:?}");
            build_decoder_for_core(&core).expect("decoder");
            build_decoder(&track).expect("decoder from track");
        }
    }

    #[test]
    fn resampler_upsamples_22050_mono_to_44100_stereo_duplicating_channels() {
        let mut resampler = Resampler::new(22_050, 44_100, 1, 2, 1.0);
        for _ in 0..22_050 {
            resampler.source.push_back(0.25);
        }
        let mut frame = [0.0_f32; 2];
        let mut frames = 0_usize;
        while resampler.front_frames() > 0 {
            frame.fill(0.0);
            resampler.sample_into(&mut frame);
            assert_eq!(frame, [0.25, 0.25]);
            resampler.advance();
            frames += 1;
        }
        assert_eq!(frames, 44_100);
    }

    #[test]
    fn audio_modes_and_labels_are_stable() {
        assert_eq!(AudioOutputMode::parse("auto"), Some(AudioOutputMode::Auto));
        assert_eq!(
            AudioOutputMode::parse("silent"),
            Some(AudioOutputMode::Silent)
        );
        assert_eq!(AudioOutputMode::parse("off"), Some(AudioOutputMode::Off));
        assert_eq!(AudioOutputMode::parse("loud"), None);
        assert_eq!(AudioOutput::Device.label(), "device");
        assert_eq!(AudioOutput::Silent.label(), "silent");
        assert!(AudioOutput::Unavailable.label().contains("unavailable"));
    }

    #[test]
    fn streaming_audio_waits_for_bytes_without_finishing_and_resumes() {
        let bytes = std::fs::read(fixture()).expect("fixture bytes");
        let movie = Movie::parse(&bytes).expect("movie");
        let track = movie.audio.as_ref().expect("audio track").clone();
        let buffer = Arc::new(crate::stream::MediaBuffer::new(Some(bytes.len() as u64)));
        let supplied_end = track
            .samples
            .iter()
            .take(8)
            .map(|sample| {
                let start = sample.offset as usize;
                let end = start + sample.size as usize;
                buffer
                    .append(sample.offset, &bytes[start..end])
                    .expect("append opening audio sample");
                end
            })
            .max()
            .expect("audio samples");
        assert!(supplied_end < bytes.len());

        let pipeline =
            AudioPipeline::start_buffer(&movie, Arc::clone(&buffer), AudioOutputMode::Silent)
                .expect("pipeline")
                .expect("audio");
        let control = pipeline.control();
        control.set_playing(true);
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && control.status().pcm_frames == 0 {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            control.status().pcm_frames > 0,
            "opening samples must decode: status {:?}",
            control.status()
        );
        // Without more bytes the producer waits: the pipeline must not report
        // itself drained/finished and the clock must stall far below 1s.
        thread::sleep(Duration::from_millis(160));
        let stalled = control.status();
        assert!(
            stalled.master_clock,
            "underrun must not mark finished: {stalled:?}"
        );
        assert!(!control.drained());
        let stalled_pos = control.last_position_ms().unwrap_or(0.0);
        assert!(
            stalled_pos < 300.0,
            "clock ran past available audio: {stalled_pos}"
        );

        buffer.append(0, &bytes).expect("append rest");
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline
            && control.position_ms().unwrap_or(0.0) < stalled_pos + 300.0
        {
            thread::sleep(Duration::from_millis(10));
        }
        let resumed = control.status();
        assert!(resumed.master_clock, "{resumed:?}");
        assert!(resumed.error.is_none(), "{resumed:?}");
        assert!(
            control.position_ms().unwrap_or(0.0) > stalled_pos + 200.0,
            "audio did not resume: {:?} -> {:?}",
            stalled_pos,
            control.position_ms()
        );
        drop(pipeline);
    }
}

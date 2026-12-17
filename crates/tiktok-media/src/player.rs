//! Worker-thread playback engine: bounded frame queue, audio-master timeline,
//! seek-to-keyframe, play/pause/speed/loop and clean teardown.
//!
//! The UI thread never decodes. It reads a [`PlaybackSnapshot`], applies user
//! controls, and takes at most the latest due frame per paint. The worker
//! decodes access units in container decode order, maps decoded pictures to
//! display-order PTS values, drops frames before a seek target, and stops
//! decoding when the bounded queue is full or playback is paused.
//!
//! When an audio track is decoded the clock is the number of frames the output
//! sink has actually consumed, corrected for the device's predicted latency.
//! The video presenter then compares each frame PTS against that clock, keeping
//! A/V drift bounded. If audio is off, unavailable, or has drained past the end
//! of its (usually slightly shorter) track, the engine hands the clock back to
//! a monotonic wall clock anchored at the last audio position.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::audio::{AudioControl, AudioOutputMode, AudioPipeline, AudioStatus};
use crate::decode::{OpenH264Backend, yuv_to_frame};
use crate::mp4::{Movie, open_movie};
use crate::stream::{MediaBuffer, read_sample};
use crate::{Frame, MediaError, VideoBackend};

/// Default decoded-frame queue bound (ADR-0013 invariant: ~8–12 frames).
pub const DEFAULT_READY_FRAMES: usize = 8;
/// Minimum queue bound accepted by [`PlayerOptions`].
pub const MIN_READY_FRAMES: usize = 2;
/// Maximum queue bound accepted by [`PlayerOptions`].
pub const MAX_READY_FRAMES: usize = 32;
/// Tolerance in milliseconds when selecting a frame to present.
const PRESENT_TOLERANCE_MS: i64 = 18;
/// Bounded worker wait while playing/looping so clock milestones (end of
/// clip, loop restart) are noticed even when no frame is taken.
const PLAYING_POLL: Duration = Duration::from_millis(50);
/// Worker retry period while the next media sample has not arrived yet.
const NEED_BYTES_POLL: Duration = Duration::from_millis(4);

/// Audio track metadata parsed from the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioInfo {
    pub codec: &'static str,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone)]
pub struct PlayerOptions {
    pub loop_enabled: bool,
    pub max_queue: usize,
    /// Where decoded audio goes. [`AudioOutputMode::Silent`] still decodes the
    /// real track and drives the master clock without touching a device, which
    /// keeps unit tests and headless runs deterministic.
    pub audio: AudioOutputMode,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        Self {
            loop_enabled: false,
            max_queue: DEFAULT_READY_FRAMES,
            audio: AudioOutputMode::Silent,
        }
    }
}

/// Read-only state snapshot for the UI/binary.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackSnapshot {
    pub position_ms: u64,
    pub duration_ms: u64,
    pub playing: bool,
    pub ended: bool,
    /// While paused, a seek preview frame is still decoding or waiting to be
    /// taken by the UI.
    pub preview_pending: bool,
    /// The engine is playing but the frame queue is empty (initial load or
    /// after an underrun); a settled paused engine is not buffering.
    pub buffering: bool,
    pub queue_len: usize,
    pub max_queue: usize,
    pub decoded_frames: u64,
    pub dropped_frames: u64,
    pub width: u32,
    pub height: u32,
    pub audio: Option<AudioInfo>,
    /// Real-time state of the audio sink that is driving the clock, if any.
    pub audio_status: Option<AudioStatus>,
    /// Why audio decoding/output was disabled, if it was (video still plays).
    pub audio_error: Option<String>,
    pub generation: u64,
    pub error: Option<String>,
}

struct State {
    playing: bool,
    speed: f32,
    loop_enabled: bool,
    base_ms: u64,
    anchor: Option<Instant>,
    duration_ms: u64,
    ended: bool,
    closed: bool,
    seek_request: Option<u64>,
    generation: u64,
    preview_decode: bool,
    awaiting_preview: bool,
    queue: VecDeque<Frame>,
    max_queue: usize,
    width: u32,
    height: u32,
    audio: Option<AudioInfo>,
    audio_clock: Option<AudioControl>,
    audio_master: bool,
    audio_error: Option<String>,
    decoded_frames: u64,
    dropped_frames: u64,
    error: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    signal: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Park the worker until a control changes the state or the bounded
    /// timeout expires. The state guard is held while the worker decides to
    /// wait and released atomically by the condvar, so notifications sent
    /// under the same mutex cannot be lost.
    fn wait<'a>(
        &self,
        guard: std::sync::MutexGuard<'a, State>,
        timeout: Option<Duration>,
    ) -> std::sync::MutexGuard<'a, State> {
        match timeout {
            Some(timeout) => match self.signal.wait_timeout(guard, timeout) {
                Ok((guard, _)) => guard,
                Err(poisoned) => poisoned.into_inner().0,
            },
            None => match self.signal.wait(guard) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            },
        }
    }

    /// Wake the worker after a state change. Callers hold the state lock.
    fn notify(&self) {
        self.signal.notify_all();
    }
}

fn current_position(state: &State, now: Instant) -> u64 {
    if state.audio_master
        && let Some(control) = &state.audio_clock
        && let Some(position) = control.position_ms()
    {
        return position.clamp(0.0, state.duration_ms as f64) as u64;
    }
    let raw = if state.playing {
        let elapsed_ms = state
            .anchor
            .map(|anchor| now.saturating_duration_since(anchor).as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        state.base_ms as f64 + elapsed_ms * f64::from(state.speed)
    } else {
        state.base_ms as f64
    };
    raw.clamp(0.0, state.duration_ms as f64) as u64
}

/// Hand the clock back to the wall clock once the audio sink drains or fails.
/// The handover is anchored at the last audible position so video ends at the
/// container duration even when the AAC track is a few milliseconds shorter.
fn sync_audio(state: &mut State, now: Instant) {
    if !state.audio_master {
        return;
    }
    let Some(control) = &state.audio_clock else {
        state.audio_master = false;
        return;
    };
    if control.master_clock() {
        return;
    }
    let last = control
        .last_position_ms()
        .unwrap_or(state.base_ms as f64)
        .clamp(0.0, state.duration_ms as f64);
    state.base_ms = last as u64;
    state.anchor = if state.playing { Some(now) } else { None };
    state.audio_master = false;
}

fn sync_clock(state: &mut State, now: Instant) {
    sync_audio(state, now);
    let position = current_position(state, now);
    if state.playing && state.duration_ms > 0 && position >= state.duration_ms {
        state.base_ms = state.duration_ms;
        state.anchor = None;
        if state.loop_enabled {
            // Keep `playing` true; the worker restarts the clip from 0 once
            // the clock reaches duration. Clamped at duration until then.
        } else {
            state.playing = false;
            state.ended = true;
        }
    }
}

fn rebase_clock(state: &mut State, now: Instant) {
    sync_audio(state, now);
    let position = current_position(state, now);
    state.base_ms = position;
    state.anchor = if state.playing && position < state.duration_ms {
        Some(now)
    } else {
        None
    };
}

struct Cursor {
    backend: OpenH264Backend,
    sample_index: usize,
    display_pts: Vec<i64>,
    display_index: usize,
    pending: VecDeque<Frame>,
    flushed: bool,
    eos: bool,
    target_ms: u64,
    dropped_before_target: u64,
}

impl Cursor {
    fn new(movie: &Movie, target_ms: u64) -> Result<Self, MediaError> {
        let target = target_ms.min(movie.duration_ms);
        let video = &movie.video;
        let keyframe_index = movie.video_keyframe_index_at(target);
        let mut display_pts: Vec<i64> = video.samples[keyframe_index..]
            .iter()
            .map(|sample| movie.video_pts_ms(sample))
            .collect();
        display_pts.sort_unstable();
        let backend = OpenH264Backend::new(&video.avc)?;
        Ok(Self {
            backend,
            sample_index: keyframe_index,
            display_pts,
            display_index: 0,
            pending: VecDeque::new(),
            flushed: false,
            eos: false,
            target_ms: target,
            dropped_before_target: 0,
        })
    }

    fn target_ms(&self) -> u64 {
        self.target_ms
    }

    fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn is_eos(&self) -> bool {
        self.eos
    }

    fn take_dropped_before_target(&mut self) -> u64 {
        std::mem::take(&mut self.dropped_before_target)
    }

    fn peek_pts(&self) -> i64 {
        self.display_pts
            .get(self.display_index)
            .copied()
            .unwrap_or_else(|| {
                self.display_pts
                    .last()
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(33)
            })
    }

    fn next_pts(&mut self) -> i64 {
        let pts = self.peek_pts();
        self.display_index += 1;
        pts
    }

    fn accept(&mut self, mut frame: Frame) {
        let pts = self.next_pts();
        frame.pts_ms = pts;
        if pts < self.target_ms as i64 {
            self.dropped_before_target += 1;
        } else {
            self.pending.push_back(frame);
        }
    }

    fn step(&mut self, movie: &Movie, buffer: &MediaBuffer) -> Result<Step, MediaError> {
        if let Some(frame) = self.pending.pop_front() {
            if self.flushed && self.pending.is_empty() {
                self.eos = true;
            }
            return Ok(Step::Frame(Some(frame)));
        }
        if self.flushed {
            self.eos = true;
            return Ok(Step::Frame(None));
        }
        if self.sample_index >= movie.video.samples.len() {
            let frames = self.backend.flush()?;
            self.flushed = true;
            for frame in frames {
                self.accept(frame);
            }
            if self.pending.is_empty() {
                self.eos = true;
            }
            return Ok(Step::Frame(self.pending.pop_front()));
        }
        let sample = movie.video.samples[self.sample_index];
        let Some(data) = read_sample(buffer, &sample)? else {
            return Ok(Step::NeedBytes);
        };
        self.sample_index += 1;
        let sample_bytes = data.as_slice();
        let pts = self.peek_pts();
        if pts < self.target_ms as i64 {
            // Decode reference frames before a seek target without paying for
            // RGBA conversion; only the picture presented at the target needs
            // pixels on the UI thread.
            if self.backend.decode_discard(sample_bytes)? {
                self.display_index += 1;
                self.dropped_before_target += 1;
            }
            return Ok(Step::Frame(None));
        }
        let color = self.backend.color();
        let decoded = self
            .backend
            .decode_picture(sample_bytes, |yuv| yuv_to_frame(yuv, pts, color))?;
        if let Some(frame) = decoded {
            self.display_index += 1;
            self.pending.push_back(frame);
            return Ok(Step::Frame(self.pending.pop_front()));
        }
        Ok(Step::Frame(None))
    }
}

enum Step {
    Frame(Option<Frame>),
    NeedBytes,
}

/// Playback engine owning the worker thread and the shared state.
pub struct PlaybackEngine {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    audio: Option<AudioPipeline>,
}

impl PlaybackEngine {
    /// Open a local MP4, parse it synchronously, and start the decode worker.
    pub fn open(path: &Path, options: PlayerOptions) -> Result<Self, MediaError> {
        let (movie, bytes) = open_movie(path)?;
        Self::start(movie, Arc::new(MediaBuffer::from_bytes(bytes)), options)
    }

    /// Open an in-memory MP4 (e.g. a live variant fetched within the asset cap),
    /// parse it synchronously, and start the decode worker.
    pub fn open_bytes(bytes: Vec<u8>, options: PlayerOptions) -> Result<Self, MediaError> {
        let movie = Movie::parse(&bytes)?;
        Self::start(movie, Arc::new(MediaBuffer::from_bytes(bytes)), options)
    }

    /// Open a parsed movie backed by a growing/sparse streaming buffer. The
    /// worker blocks on missing samples and resumes as chunks append.
    pub fn open_stream(
        movie: Movie,
        buffer: Arc<MediaBuffer>,
        options: PlayerOptions,
    ) -> Result<Self, MediaError> {
        Self::start(movie, buffer, options)
    }

    fn start(
        movie: Movie,
        bytes: Arc<MediaBuffer>,
        options: PlayerOptions,
    ) -> Result<Self, MediaError> {
        let duration_ms = movie.duration_ms;
        let audio = movie.audio.as_ref().map(|track| AudioInfo {
            codec: track.codec,
            sample_rate: track.sample_rate,
            channels: track.channels,
        });
        // Start audio before the video worker so the clock is already running
        // when the first frame is presented. A decode/output failure degrades
        // to the wall clock rather than failing video playback.
        let (audio_pipeline, audio_clock, audio_error) = match options.audio {
            AudioOutputMode::Off => (None, None, None),
            mode => match AudioPipeline::start_buffer(&movie, Arc::clone(&bytes), mode) {
                Ok(Some(pipeline)) => {
                    let control = pipeline.control();
                    control.set_playing(true);
                    (Some(pipeline), Some(control), None)
                }
                Ok(None) => (None, None, None),
                Err(error) => (None, None, Some(error.to_string())),
            },
        };
        let max_queue = options.max_queue.clamp(MIN_READY_FRAMES, MAX_READY_FRAMES);
        let state = State {
            playing: true,
            speed: 1.0,
            loop_enabled: options.loop_enabled,
            base_ms: 0,
            anchor: Some(Instant::now()),
            duration_ms,
            ended: false,
            closed: false,
            seek_request: Some(0),
            generation: 1,
            preview_decode: false,
            awaiting_preview: false,
            queue: VecDeque::with_capacity(max_queue),
            max_queue,
            width: movie.video.width,
            height: movie.video.height,
            audio,
            audio_master: audio_clock.is_some(),
            audio_clock,
            audio_error,
            decoded_frames: 0,
            dropped_frames: 0,
            error: None,
        };
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            signal: Condvar::new(),
        });
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("tiktok-media-decode".to_owned())
            .spawn(move || worker_loop(movie, bytes, worker_shared))
            .map_err(|error| MediaError::Io(format!("spawn decode worker: {error}")))?;
        Ok(Self {
            shared,
            worker: Some(worker),
            audio: audio_pipeline,
        })
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        let now = Instant::now();
        let mut state = self.shared.lock();
        sync_clock(&mut state, now);
        let audio_status = state.audio_clock.as_ref().map(AudioControl::status);
        let snapshot = PlaybackSnapshot {
            position_ms: current_position(&state, now),
            duration_ms: state.duration_ms,
            playing: state.playing,
            ended: state.ended,
            preview_pending: !state.playing && (state.preview_decode || state.awaiting_preview),
            buffering: state.playing
                && state.queue.is_empty()
                && !state.ended
                && state.error.is_none(),
            queue_len: state.queue.len(),
            max_queue: state.max_queue,
            decoded_frames: state.decoded_frames,
            dropped_frames: state.dropped_frames,
            width: state.width,
            height: state.height,
            audio: state.audio.clone(),
            audio_status,
            audio_error: state.audio_error.clone(),
            generation: state.generation,
            error: state.error.clone(),
        };
        self.shared.notify();
        snapshot
    }

    pub fn set_playing(&self, playing: bool) {
        let now = Instant::now();
        let mut state = self.shared.lock();
        if playing {
            sync_clock(&mut state, now);
            let at_end = state.ended
                || (state.duration_ms > 0 && current_position(&state, now) >= state.duration_ms);
            if at_end {
                state.ended = false;
                state.playing = true;
                state.base_ms = 0;
                state.anchor = Some(now);
                state.seek_request = Some(0);
                state.preview_decode = false;
                state.awaiting_preview = false;
                state.generation = state.generation.wrapping_add(1);
                let cleared = state.queue.len() as u64;
                state.dropped_frames += cleared;
                state.queue.clear();
                if let Some(control) = &state.audio_clock
                    && !control.failed()
                {
                    control.seek_ms(0);
                    state.audio_master = true;
                }
            } else {
                let position = current_position(&state, now);
                state.playing = true;
                state.base_ms = position;
                state.anchor = if position < state.duration_ms {
                    Some(now)
                } else {
                    None
                };
            }
            if let Some(control) = &state.audio_clock {
                control.set_playing(true);
            }
        } else {
            let position = current_position(&state, now);
            state.base_ms = position;
            state.anchor = None;
            state.playing = false;
            state.preview_decode = false;
            if let Some(control) = &state.audio_clock {
                control.set_playing(false);
            }
        }
        self.shared.notify();
    }

    pub fn toggle_playing(&self) -> bool {
        let snapshot = self.snapshot();
        let next = !snapshot.playing;
        self.set_playing(next);
        next
    }

    pub fn seek_ms(&self, target_ms: u64) {
        let now = Instant::now();
        let mut state = self.shared.lock();
        let target = target_ms.min(state.duration_ms);
        state.base_ms = target;
        state.ended = false;
        state.anchor = if state.playing { Some(now) } else { None };
        state.seek_request = Some(target);
        state.preview_decode = !state.playing;
        state.awaiting_preview = false;
        state.generation = state.generation.wrapping_add(1);
        let cleared = state.queue.len() as u64;
        state.dropped_frames += cleared;
        state.queue.clear();
        if let Some(control) = &state.audio_clock
            && !control.failed()
        {
            control.seek_ms(target);
            state.audio_master = true;
        }
        self.shared.notify();
    }

    pub fn seek_fraction(&self, fraction: f32) {
        let duration = self.shared.lock().duration_ms;
        let target = (f64::from(fraction.clamp(0.0, 1.0)) * duration as f64).round() as u64;
        self.seek_ms(target);
    }

    pub fn set_speed(&self, speed: f32) {
        let speed = speed.clamp(0.25, 4.0);
        let now = Instant::now();
        let mut state = self.shared.lock();
        if let Some(control) = &state.audio_clock
            && !control.failed()
        {
            control.set_speed(speed);
        }
        rebase_clock(&mut state, now);
        state.speed = speed;
        self.shared.notify();
    }

    /// Set the output gain (0.0–1.0). Applied with a short ramp by the sink.
    pub fn set_volume(&self, volume: f32) {
        if let Some(control) = &self.shared.lock().audio_clock {
            control.set_volume(volume);
        }
    }

    /// Mute/unmute output while the clock keeps running (audio is not paused).
    pub fn set_muted(&self, muted: bool) {
        if let Some(control) = &self.shared.lock().audio_clock {
            control.set_muted(muted);
        }
    }

    pub fn set_loop(&self, enabled: bool) {
        let mut state = self.shared.lock();
        state.loop_enabled = enabled;
        self.shared.notify();
    }

    pub fn position_ms(&self) -> u64 {
        let now = Instant::now();
        let mut state = self.shared.lock();
        sync_clock(&mut state, now);
        current_position(&state, now)
    }

    /// Take the latest decoded frame that is due at the current clock position.
    ///
    /// If several frames are due (e.g. a slow UI frame), older ones are
    /// dropped and the newest is returned. While paused, a pending seek
    /// preview is delivered once.
    pub fn take_frame(&self) -> Option<Frame> {
        let now = Instant::now();
        let mut state = self.shared.lock();
        sync_clock(&mut state, now);
        let frame = if !state.playing && state.awaiting_preview {
            if let Some(frame) = state.queue.pop_front() {
                state.awaiting_preview = false;
                state.preview_decode = false;
                Some(frame)
            } else {
                None
            }
        } else {
            let position = current_position(&state, now) as i64;
            let tolerance = if state.playing {
                PRESENT_TOLERANCE_MS
            } else {
                1
            };
            let mut chosen: Option<Frame> = None;
            while let Some(front) = state.queue.front() {
                if front.pts_ms > position + tolerance {
                    break;
                }
                let frame = state.queue.pop_front().expect("front checked");
                if chosen.is_some() {
                    state.dropped_frames += 1;
                }
                chosen = Some(frame);
            }
            chosen
        };
        if frame.is_some() {
            self.shared.notify();
        }
        frame
    }

    /// Stop the worker and join it. Idempotent.
    pub fn close(&mut self) {
        {
            let mut state = self.shared.lock();
            state.closed = true;
            if let Some(control) = &state.audio_clock {
                control.set_playing(false);
            }
            self.shared.notify();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(mut audio) = self.audio.take() {
            audio.close();
        }
    }
}

impl Drop for PlaybackEngine {
    fn drop(&mut self) {
        self.close();
    }
}

fn worker_loop(movie: Movie, buffer: Arc<MediaBuffer>, shared: Arc<Shared>) {
    let mut cursor: Option<Cursor> = None;
    let mut current_generation = 0_u64;
    loop {
        let now = Instant::now();
        enum Action {
            Stop,
            Reset(u64),
            Step,
            /// Park on the condvar: indefinitely while paused with nothing to
            /// decode, or for a bounded poll while playing/looping.
            Wait(Option<Duration>),
        }
        let mut guard = shared.lock();
        let action = {
            let state = &mut *guard;
            if state.closed {
                Action::Stop
            } else {
                sync_clock(state, now);
                if let Some(target) = state.seek_request.take() {
                    current_generation = state.generation;
                    Action::Reset(target)
                } else if state.loop_enabled
                    && state.playing
                    && state.duration_ms > 0
                    && current_position(state, now) >= state.duration_ms
                {
                    // Loop restart: reset the clock and cursor while keeping
                    // the playing state. The old decode generation is
                    // abandoned even if the worker had not reached EOS yet.
                    state.base_ms = 0;
                    state.anchor = if state.playing { Some(now) } else { None };
                    state.ended = false;
                    state.seek_request = None;
                    state.preview_decode = false;
                    state.awaiting_preview = false;
                    state.generation = state.generation.wrapping_add(1);
                    current_generation = state.generation;
                    let cleared = state.queue.len() as u64;
                    state.dropped_frames += cleared;
                    state.queue.clear();
                    if let Some(control) = &state.audio_clock
                        && !control.failed()
                    {
                        control.seek_ms(0);
                        state.audio_master = true;
                    }
                    Action::Reset(0)
                } else if state.error.is_some() {
                    Action::Wait(wait_timeout(state))
                } else if cursor.is_none() {
                    current_generation = state.generation;
                    Action::Reset(0)
                } else {
                    let wants = state.playing || state.preview_decode;
                    let has_room = state.queue.len() < state.max_queue;
                    let pending = cursor.as_ref().is_some_and(Cursor::has_pending);
                    let can_decode = cursor
                        .as_ref()
                        .is_some_and(|cursor| !cursor.is_eos() && !cursor.flushed);
                    if has_room && (pending || (wants && can_decode)) {
                        Action::Step
                    } else {
                        Action::Wait(wait_timeout(state))
                    }
                }
            }
        };
        match action {
            Action::Stop => break,
            Action::Wait(timeout) => {
                let _guard = shared.wait(guard, timeout);
            }
            Action::Reset(target) => {
                drop(guard);
                match Cursor::new(&movie, target) {
                    Ok(new_cursor) => cursor = Some(new_cursor),
                    Err(error) => {
                        let mut state = shared.lock();
                        if current_generation == state.generation {
                            state.error = Some(error.to_string());
                            shared.notify();
                        }
                        cursor = None;
                    }
                }
            }
            Action::Step => {
                drop(guard);
                let Some(active) = cursor.as_mut() else {
                    continue;
                };
                let result = active.step(&movie, &buffer);
                let dropped_before_target = active.take_dropped_before_target();
                let target_ms = active.target_ms();
                let eos_now = active.is_eos();
                let mut state = shared.lock();
                if state.closed || current_generation != state.generation {
                    continue;
                }
                state.dropped_frames += dropped_before_target;
                let result = match result {
                    Ok(Step::Frame(frame)) => Ok(frame),
                    Ok(Step::NeedBytes) => {
                        drop(state);
                        thread::sleep(NEED_BYTES_POLL);
                        continue;
                    }
                    Err(error) => Err(error),
                };
                match result {
                    Ok(Some(frame)) => {
                        if state.seek_request.is_some() {
                            continue;
                        }
                        if !state.playing
                            && state.preview_decode
                            && frame.pts_ms >= target_ms as i64
                        {
                            state.preview_decode = false;
                            state.awaiting_preview = true;
                        }
                        if state.queue.len() >= state.max_queue {
                            state.dropped_frames += 1;
                        } else {
                            state.queue.push_back(frame);
                            state.decoded_frames += 1;
                        }
                    }
                    Ok(None) => {
                        if eos_now && state.preview_decode && !state.playing {
                            state.preview_decode = false;
                            state.awaiting_preview = false;
                        }
                    }
                    Err(error) => {
                        if state.seek_request.is_none() {
                            state.error = Some(error.to_string());
                        }
                    }
                }
            }
        }
    }
}

/// While playing, poll for clock milestones; while paused, sleep until a
/// control wakes the worker.
fn wait_timeout(state: &State) -> Option<Duration> {
    state.playing.then_some(PLAYING_POLL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Instant;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/media/testh264_3s.mp4")
    }

    fn wait_for_frame(engine: &PlaybackEngine, timeout: Duration) -> Option<Frame> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(frame) = engine.take_frame() {
                return Some(frame);
            }
            thread::sleep(Duration::from_millis(2));
        }
        None
    }

    #[test]
    fn opens_the_fixture_and_emits_decoded_frames() {
        let engine = PlaybackEngine::open(&fixture(), PlayerOptions::default()).expect("engine");
        let snapshot = engine.snapshot();
        assert_eq!(snapshot.width, 1080);
        assert_eq!(snapshot.height, 1920);
        assert_eq!(snapshot.duration_ms, 3066);
        assert_eq!(snapshot.max_queue, DEFAULT_READY_FRAMES);
        assert_eq!(
            snapshot.audio,
            Some(AudioInfo {
                codec: "AAC-LC",
                sample_rate: 44100,
                channels: 2
            })
        );
        let frame = wait_for_frame(&engine, Duration::from_secs(2)).expect("first frame");
        assert_eq!((frame.width, frame.height), (1080, 1920));
        assert_eq!(frame.format, crate::PixelFormat::Rgba);
        assert_eq!(frame.data.len(), 1080 * 1920 * 4);
        assert!(frame.pts_ms >= 0);
        assert!(engine.snapshot().decoded_frames >= 1);
    }

    #[test]
    fn opens_from_in_memory_bytes_and_rejects_garbage() {
        let bytes = std::fs::read(fixture()).expect("fixture bytes");
        let engine = PlaybackEngine::open_bytes(bytes, PlayerOptions::default()).expect("engine");
        assert_eq!(engine.snapshot().duration_ms, 3066);
        assert!(wait_for_frame(&engine, Duration::from_secs(2)).is_some());
        let error = PlaybackEngine::open_bytes(vec![0; 16], PlayerOptions::default())
            .err()
            .expect("malformed bytes must fail");
        assert!(matches!(error, MediaError::Malformed(_)), "{error:?}");
    }

    #[test]
    fn queue_is_bounded_and_drops_are_counted() {
        let engine = PlaybackEngine::open(
            &fixture(),
            PlayerOptions {
                loop_enabled: false,
                max_queue: 2,
                ..PlayerOptions::default()
            },
        )
        .expect("engine");
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && engine.snapshot().decoded_frames == 0 {
            let _ = engine.take_frame();
            thread::sleep(Duration::from_millis(4));
        }
        let snapshot = engine.snapshot();
        assert!(snapshot.decoded_frames >= 1, "{snapshot:?}");
        assert!(snapshot.queue_len <= 2, "queue_len {}", snapshot.queue_len);
        assert_eq!(snapshot.max_queue, 2);
    }

    #[test]
    fn pause_seek_speed_and_preview_work() {
        let engine = PlaybackEngine::open(&fixture(), PlayerOptions::default()).expect("engine");
        let first = wait_for_frame(&engine, Duration::from_secs(2)).expect("first frame");
        assert!(
            first.pts_ms >= 0 && first.pts_ms <= 200,
            "pts {}",
            first.pts_ms
        );
        engine.set_playing(false);
        assert!(!engine.snapshot().playing);
        let started = Instant::now();
        engine.seek_ms(1500);
        let mut preview = None;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            if let Some(frame) = engine.take_frame() {
                preview = Some(frame);
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let preview = preview.expect("paused seek preview");
        let seek_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert!(
            (1450..=1583).contains(&preview.pts_ms),
            "pts {}",
            preview.pts_ms
        );
        // Debug-profile decode is much slower than release; the release
        // benchmark records the real warm-seek latency.
        assert!(seek_ms < 5000.0, "warm seek took {seek_ms}ms");
        assert_eq!(engine.snapshot().position_ms, 1500);
        engine.set_speed(2.0);
        assert!((engine.snapshot().position_ms as i64 - 1500).abs() <= 5);
        engine.set_playing(true);
        thread::sleep(Duration::from_millis(80));
        assert!(engine.snapshot().position_ms > 1500);
    }

    #[test]
    fn reaches_end_and_restarts_when_played_again() {
        let engine = PlaybackEngine::open(&fixture(), PlayerOptions::default()).expect("engine");
        assert!(wait_for_frame(&engine, Duration::from_secs(2)).is_some());
        engine.seek_ms(2950);
        engine.set_speed(4.0);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !engine.snapshot().ended {
            let _ = engine.take_frame();
            thread::sleep(Duration::from_millis(5));
        }
        let snapshot = engine.snapshot();
        assert!(snapshot.ended, "{snapshot:?}");
        assert_eq!(snapshot.position_ms, snapshot.duration_ms);
        engine.set_playing(true);
        assert!(!engine.snapshot().ended);
        thread::sleep(Duration::from_millis(20));
        assert!(engine.snapshot().position_ms < 500);
    }

    #[test]
    fn audio_clock_drives_position_and_off_falls_back() {
        let engine = PlaybackEngine::open(&fixture(), PlayerOptions::default()).expect("engine");
        let status = engine.snapshot().audio_status.expect("audio status");
        assert_eq!(status.output, crate::audio::AudioOutput::Silent);
        assert!(status.master_clock);
        assert_eq!(status.sink_sample_rate, 44_100);
        assert_eq!(status.sink_channels, 2);
        engine.set_volume(0.5);
        engine.set_muted(true);
        engine.set_muted(false);
        engine.set_playing(false);
        engine.seek_ms(2000);
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut preview = None;
        while Instant::now() < deadline {
            if let Some(frame) = engine.take_frame() {
                preview = Some(frame);
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let preview = preview.expect("paused seek preview drives video from the audio clock");
        assert!(
            (1950..=2100).contains(&preview.pts_ms),
            "pts {}",
            preview.pts_ms
        );
        // Paused: the audio clock is frozen exactly at the seek target.
        assert_eq!(engine.snapshot().position_ms, 2000);

        let off = PlaybackEngine::open(
            &fixture(),
            PlayerOptions {
                audio: AudioOutputMode::Off,
                ..PlayerOptions::default()
            },
        )
        .expect("engine");
        assert!(off.snapshot().audio_status.is_none());
        thread::sleep(Duration::from_millis(40));
        assert!(off.snapshot().position_ms >= 20);
    }

    #[test]
    fn loop_restarts_without_ending() {
        let engine = PlaybackEngine::open(
            &fixture(),
            PlayerOptions {
                loop_enabled: true,
                max_queue: 4,
                ..PlayerOptions::default()
            },
        )
        .expect("engine");
        assert!(wait_for_frame(&engine, Duration::from_secs(2)).is_some());
        engine.seek_ms(3000);
        engine.set_speed(4.0);
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut wrapped = false;
        let mut previous = 3000_u64;
        while Instant::now() < deadline {
            let position = engine.snapshot().position_ms;
            if position + 500 < previous {
                wrapped = true;
                break;
            }
            previous = position;
            let _ = engine.take_frame();
            thread::sleep(Duration::from_millis(5));
        }
        assert!(wrapped, "loop did not restart");
        assert!(!engine.snapshot().ended);
    }

    #[test]
    fn progressive_stream_waits_for_samples_and_resumes_as_chunks_append() {
        let bytes = std::fs::read(fixture()).expect("fixture bytes");
        let movie = crate::mp4::Movie::parse(&bytes).expect("movie");
        let buffer = Arc::new(MediaBuffer::new(Some(bytes.len() as u64)));
        // Supply a few opening samples (enough for decoder latency) but leave
        // the rest of the file unbuffered so the worker must pause.
        let mut supplied_end = 0_usize;
        for sample in movie.video.samples.iter().take(8) {
            let start = sample.offset as usize;
            let end = start + sample.size as usize;
            buffer
                .append(sample.offset, &bytes[start..end])
                .expect("append opening sample");
            supplied_end = supplied_end.max(end);
        }
        assert!(
            supplied_end < bytes.len(),
            "fixture should have unsupplied tail"
        );

        let engine = PlaybackEngine::open_stream(
            movie,
            Arc::clone(&buffer),
            PlayerOptions {
                audio: AudioOutputMode::Off,
                ..PlayerOptions::default()
            },
        )
        .expect("stream engine");

        let first_frame = wait_for_frame(&engine, Duration::from_secs(2))
            .unwrap_or_else(|| panic!("first frame: {:?}", engine.snapshot()));
        assert!(first_frame.pts_ms <= 200);
        // The next sample has not arrived: the worker must wait instead of
        // ending or failing, and playback reports buffering.
        thread::sleep(Duration::from_millis(60));
        let stalled = engine.snapshot();
        assert!(stalled.buffering, "{stalled:?}");
        assert!(!stalled.ended);
        assert!(stalled.error.is_none());
        let decoded_before = stalled.decoded_frames;

        buffer.append(0, &bytes).expect("append rest");
        let next = wait_for_frame(&engine, Duration::from_secs(2)).expect("resumed frame");
        assert!(next.pts_ms >= 0);
        assert!(engine.snapshot().decoded_frames > decoded_before);
    }
}

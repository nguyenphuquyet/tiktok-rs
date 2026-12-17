//! Progressive HTTP Range media streaming for the desktop runtime.
//!
//! Metadata (`ftyp` + `moov`, including a tail `moov`) is discovered first from
//! sparse ranges. The decoder starts on the first chunk while the worker keeps
//! downloading 1.5–2 MiB chunks continuously from byte 0 to the end of the file
//! until the entire clip is buffered and cached. An unbuffered seek fetches the
//! target keyframe chunk first for immediate playback and then resumes filling
//! every missing byte; item switches cancel cooperatively.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tiktok_media::stream::MediaBuffer;
use tiktok_media::{MediaError, MetadataStep, Movie, parse_movie_metadata};
use tiktok_store::MediaCache;
use tiktok_store::MediaWrite;
use tiktok_web::{MediaFetch, MediaLimits, Url};

use crate::{
    AnonymousClient, AppError, MAX_MEDIA_ATTEMPTS, MediaService, MediaSource, media_cache_key,
    media_error, policy_error,
};

/// Preferred progressive chunk size (~3–5 seconds of a typical feed video).
pub const MEDIA_CHUNK_BYTES: u64 = 1_572_864;
const MAX_METADATA_FETCHES: u32 = 16;

/// What one `pump` call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamPump {
    /// A chunk was fetched and appended; the caller pumps again immediately.
    Fetched,
    /// No network source is available or the server made no forward progress.
    Waiting,
    /// The entire file is contiguous in memory (and cached if configured).
    Complete { cache_path: Option<PathBuf> },
    /// The stream ended without contiguous coverage of the whole file.
    EndOfStream,
}

/// A live progressive stream: parsed movie metadata plus the growing buffer.
pub struct MediaStream {
    item_id: String,
    url: Url,
    source: MediaSource,
    movie: Movie,
    buffer: Arc<MediaBuffer>,
    total_len: Option<u64>,
    client: Option<AnonymousClient>,
    key: String,
    cache: Option<Arc<Mutex<MediaCache>>>,
    url_host: String,
    url_path: String,
    fetched_at: u64,
    limits: MediaLimits,
    /// Byte offset of the keyframe/GOP anchor the decoder is reading from.
    anchor_offset: u64,
    /// Logical start of the continuous top-to-bottom download; everything
    /// before the contiguous end derived from it is already buffered.
    download_cursor: u64,
    cache_finalized: bool,
    cache_path: Option<PathBuf>,
}

impl MediaStream {
    pub fn item_id(&self) -> &str {
        &self.item_id
    }

    pub fn source(&self) -> MediaSource {
        self.source
    }

    pub fn movie(&self) -> &Movie {
        &self.movie
    }

    pub fn buffer(&self) -> Arc<MediaBuffer> {
        Arc::clone(&self.buffer)
    }

    pub fn total_len(&self) -> Option<u64> {
        self.total_len
    }

    pub fn cache_path(&self) -> Option<&std::path::Path> {
        self.cache_path.as_deref()
    }

    pub fn is_complete(&self) -> bool {
        self.buffer.is_complete()
    }

    /// Jump to the keyframe covering `target_ms`; fetch its bytes with a
    /// direct `Range` request when they are not buffered yet.
    pub async fn seek(&mut self, target_ms: u64, cancelled: &AtomicBool) -> Result<(), AppError> {
        if cancelled.load(Ordering::Relaxed) {
            return Err(AppError::Cancelled);
        }
        if let Some(message) = self.buffer.failed() {
            return Err(AppError::Media(message));
        }
        let index = self.movie.video_keyframe_index_at(target_ms);
        let sample = *self
            .movie
            .video
            .samples
            .get(index)
            .ok_or_else(|| AppError::Media("video track has no samples".to_owned()))?;
        self.anchor_offset = sample.offset;
        let len = usize::try_from(sample.size)
            .map_err(|_| AppError::Media("sample too large".to_owned()))?;
        if self
            .buffer
            .covers(sample.offset, len)
            .map_err(buffer_error)?
        {
            return Ok(());
        }
        let Some(client) = self.client.clone() else {
            return Err(AppError::Network {
                message: "offline mode",
            });
        };
        let sample_end = sample
            .offset
            .checked_add(u64::from(sample.size))
            .ok_or_else(|| AppError::Media("sample range overflow".to_owned()))?;
        let mut request_end = sample
            .offset
            .saturating_add(MEDIA_CHUNK_BYTES)
            .max(sample_end);
        if let Some(total) = self.total_len {
            if sample.offset >= total {
                return Err(AppError::Media("seek outside media".to_owned()));
            }
            request_end = request_end.min(total);
        }
        if request_end <= sample.offset {
            return Ok(());
        }
        let span = fetch_span(
            &client,
            &self.url,
            sample.offset,
            Some(request_end),
            self.limits,
            cancelled,
        )
        .await?;
        self.absorb_span(span)?;
        Ok(())
    }

    /// Download the next chunk continuously toward a complete cached file.
    ///
    /// There is no playback-buffer threshold: once the stream is open, each
    /// call fetches the next 1.5–2 MiB chunk until every byte from 0 to the end
    /// of the file is buffered. If a seek moved [`Self::anchor_offset`] outside
    /// the buffered region, the anchor chunk is fetched first for immediate
    /// playback, then the sequential fill resumes over every missing byte.
    pub async fn pump(&mut self, cancelled: &AtomicBool) -> Result<StreamPump, AppError> {
        if cancelled.load(Ordering::Relaxed) {
            return Err(AppError::Cancelled);
        }
        if let Some(message) = self.buffer.failed() {
            return Err(AppError::Media(message));
        }
        if self.buffer.is_complete() {
            let cache_path = self.finalize_cache();
            return Ok(StreamPump::Complete { cache_path });
        }
        let Some(client) = self.client.clone() else {
            return Ok(StreamPump::Waiting);
        };

        // Seek priority: fetch the keyframe chunk under the current anchor
        // before resuming the sequential fill so playback restarts right away.
        let anchor = self.anchor_offset;
        let anchor_covered = self.buffer.covers(anchor, 1).map_err(buffer_error)?;
        let anchor_in_range = self.total_len.is_none_or(|total| anchor < total);
        if !anchor_covered && anchor_in_range {
            let request_end = match self.total_len {
                Some(total) => anchor.saturating_add(MEDIA_CHUNK_BYTES).min(total),
                None => anchor.saturating_add(MEDIA_CHUNK_BYTES),
            };
            if request_end > anchor {
                let span = fetch_span(
                    &client,
                    &self.url,
                    anchor,
                    Some(request_end),
                    self.limits,
                    cancelled,
                )
                .await?;
                self.absorb_span(span)?;
                if self.buffer.is_complete() {
                    let cache_path = self.finalize_cache();
                    return Ok(StreamPump::Complete { cache_path });
                }
                return Ok(StreamPump::Fetched);
            }
        }

        // Continuous sequential fill: skip every already-buffered byte (first
        // chunk, metadata tail or seek jump) and request the next chunk with no
        // wait for playback to approach the buffer frontier.
        let request_start = self.buffer.contiguous_end_from(self.download_cursor);
        self.download_cursor = request_start;
        if let Some(total) = self.total_len
            && request_start >= total
        {
            return Ok(StreamPump::EndOfStream);
        }
        let request_end = match self.total_len {
            Some(total) => request_start.saturating_add(MEDIA_CHUNK_BYTES).min(total),
            None => request_start.saturating_add(MEDIA_CHUNK_BYTES),
        };
        if request_end <= request_start {
            return Ok(StreamPump::EndOfStream);
        }
        let span = fetch_span(
            &client,
            &self.url,
            request_start,
            Some(request_end),
            self.limits,
            cancelled,
        )
        .await?;
        self.absorb_span(span)?;
        if self.buffer.is_complete() {
            let cache_path = self.finalize_cache();
            return Ok(StreamPump::Complete { cache_path });
        }
        let advanced_to = self.buffer.contiguous_end_from(self.download_cursor);
        if advanced_to > self.download_cursor {
            self.download_cursor = advanced_to;
            Ok(StreamPump::Fetched)
        } else {
            Ok(StreamPump::Waiting)
        }
    }

    fn absorb_span(&mut self, span: FetchedSpan) -> Result<(), AppError> {
        if let Some(total) = span.total {
            if total > tiktok_media::mp4::MAX_MEDIA_BYTES as u64 {
                return Err(AppError::Media(
                    "media larger than in-memory cap".to_owned(),
                ));
            }
            if self.total_len.is_none() {
                self.buffer.set_total_len(total).map_err(buffer_error)?;
                self.total_len = Some(total);
            } else if self.total_len != Some(total) {
                return Err(AppError::Media(
                    "conflicting media length from server".to_owned(),
                ));
            }
        }
        self.buffer
            .append(span.start, &span.bytes)
            .map_err(buffer_error)?;
        Ok(())
    }

    fn finalize_cache(&mut self) -> Option<PathBuf> {
        if self.cache_finalized {
            return self.cache_path.clone();
        }
        self.cache_finalized = true;
        let Some(bytes) = self.buffer.full_bytes() else {
            return self.cache_path.clone();
        };
        if let Some(cache) = &self.cache {
            let mut guard = cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Ok(entry) = guard.put(
                MediaWrite {
                    key: &self.key,
                    item_id: &self.item_id,
                    url_host: &self.url_host,
                    url_path: &self.url_path,
                    fetched_at: self.fetched_at,
                    last_used_at: self.fetched_at,
                },
                &bytes,
            ) {
                self.cache_path = Some(entry.path);
            }
        }
        self.cache_path.clone()
    }
}

struct FetchedSpan {
    start: u64,
    bytes: Vec<u8>,
    total: Option<u64>,
}

impl MediaService {
    /// Open a progressive stream: metadata is parsed from the first 1.5 MiB
    /// chunk (plus a tail `Range` for a trailing `moov`), then the caller
    /// drives [`MediaStream::pump`]/[`MediaStream::seek`] while decoding runs.
    pub async fn open_stream(
        &self,
        item_id: &str,
        url: &str,
        now: u64,
        cancelled: &AtomicBool,
    ) -> Result<MediaStream, AppError> {
        let parsed = Url::parse(url).map_err(|_| policy_error())?;
        let key = media_cache_key(item_id, url).ok_or_else(policy_error)?;
        if let Some(payload) = self.cached(item_id, url, now) {
            let movie =
                Movie::parse(&payload.bytes).map_err(|error| AppError::Media(error.to_string()))?;
            let buffer = Arc::new(MediaBuffer::from_bytes(payload.bytes));
            let total_len = buffer.total_len();
            return Ok(MediaStream {
                item_id: payload.item_id,
                url: parsed,
                source: MediaSource::Cached,
                movie,
                buffer,
                total_len,
                client: None,
                key,
                cache: self.cache.clone(),
                url_host: String::new(),
                url_path: String::new(),
                fetched_at: now,
                limits: self.limits,
                anchor_offset: 0,
                download_cursor: total_len.unwrap_or(0),
                cache_finalized: true,
                cache_path: payload.cache_path,
            });
        }
        let Some(client) = &self.client else {
            return Err(AppError::Network {
                message: "offline mode",
            });
        };
        let host = parsed.host_str().unwrap_or_default().to_owned();
        let path = parsed.path().to_owned();

        let buffer = Arc::new(MediaBuffer::new(None));
        let mut total_len: Option<u64> = None;

        let first = fetch_span(
            client,
            &parsed,
            0,
            Some(MEDIA_CHUNK_BYTES),
            self.limits,
            cancelled,
        )
        .await?;
        if let Some(total) = first.total {
            if total > tiktok_media::mp4::MAX_MEDIA_BYTES as u64 {
                return Err(AppError::Media(
                    "media larger than in-memory cap".to_owned(),
                ));
            }
            buffer.set_total_len(total).map_err(buffer_error)?;
            total_len = Some(total);
        }
        buffer
            .append(first.start, &first.bytes)
            .map_err(buffer_error)?;

        let movie = {
            let mut metadata_fetches = 0_u32;
            loop {
                if cancelled.load(Ordering::Relaxed) {
                    return Err(AppError::Cancelled);
                }
                let ranges = buffer.ranges();
                let views: Vec<(u64, &[u8])> = ranges
                    .iter()
                    .map(|(offset, data)| (*offset, data.as_slice()))
                    .collect();
                let step = parse_movie_metadata(&views, total_len)
                    .map_err(|error| AppError::Media(error.to_string()))?;
                match step {
                    MetadataStep::Ready(movie) => break movie,
                    MetadataStep::Need { start, end } => {
                        metadata_fetches += 1;
                        if metadata_fetches > MAX_METADATA_FETCHES {
                            return Err(AppError::Media(
                                "too many metadata range requests".to_owned(),
                            ));
                        }
                        let mut request_end = end.max(start.saturating_add(MEDIA_CHUNK_BYTES));
                        if let Some(total) = total_len {
                            request_end = request_end.min(total);
                        }
                        if request_end <= start {
                            return Err(AppError::Media("metadata range outside media".to_owned()));
                        }
                        let span = fetch_span(
                            client,
                            &parsed,
                            start,
                            Some(request_end),
                            self.limits,
                            cancelled,
                        )
                        .await?;
                        if let Some(total) = span.total {
                            if total > tiktok_media::mp4::MAX_MEDIA_BYTES as u64 {
                                return Err(AppError::Media(
                                    "media larger than in-memory cap".to_owned(),
                                ));
                            }
                            if total_len.is_none() {
                                buffer.set_total_len(total).map_err(buffer_error)?;
                                total_len = Some(total);
                            } else if total_len != Some(total) {
                                return Err(AppError::Media(
                                    "conflicting media length from server".to_owned(),
                                ));
                            }
                        }
                        buffer
                            .append(span.start, &span.bytes)
                            .map_err(buffer_error)?;
                    }
                }
            }
        };

        let download_cursor = buffer.contiguous_end_from(0);
        let mut stream = MediaStream {
            item_id: item_id.to_owned(),
            url: parsed,
            source: MediaSource::Streaming,
            movie,
            buffer,
            total_len,
            client: Some(client.clone()),
            key,
            cache: self.cache.clone(),
            url_host: host,
            url_path: path,
            fetched_at: now,
            limits: self.limits,
            anchor_offset: 0,
            download_cursor,
            cache_finalized: false,
            cache_path: None,
        };
        if stream.buffer.is_complete() {
            let _ = stream.finalize_cache();
        }
        Ok(stream)
    }
}

async fn fetch_span(
    client: &AnonymousClient,
    url: &Url,
    start: u64,
    end_exclusive: Option<u64>,
    limits: MediaLimits,
    cancelled: &AtomicBool,
) -> Result<FetchedSpan, AppError> {
    let mut base_start = start;
    let mut cursor = start;
    let mut accumulated: Vec<u8> = Vec::new();
    let mut total: Option<u64> = None;
    let mut attempts = 0_u32;

    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err(AppError::Cancelled);
        }
        let request_start = cursor;
        let remaining_limit = match end_exclusive {
            Some(end) => {
                if cursor >= end {
                    return Ok(FetchedSpan {
                        start: base_start,
                        bytes: accumulated,
                        total,
                    });
                }
                usize::try_from(end - cursor)
                    .unwrap_or(usize::MAX)
                    .min(limits.max_bytes)
            }
            None => limits.max_bytes,
        };
        let request_limits = MediaLimits::with_max_bytes(remaining_limit);
        attempts += 1;
        let fetched = client
            .get_media_range(
                url.clone(),
                cursor,
                end_exclusive,
                request_limits,
                cancelled,
            )
            .await?;
        match fetched {
            MediaFetch::Ok {
                status,
                bytes,
                total: response_total,
                range_start,
                ..
            } => {
                if status != 206 {
                    // A 200 is a complete replacement body from offset 0.
                    let len = bytes.len() as u64;
                    return Ok(FetchedSpan {
                        start: 0,
                        bytes,
                        total: response_total.or(Some(len)),
                    });
                }
                let expected = cursor;
                match range_start {
                    Some(actual) if actual == expected => {}
                    Some(0) if expected > 0 => {
                        // The server restarted the range at zero; replace.
                        let len = bytes.len() as u64;
                        let inferred =
                            (end_exclusive.is_some_and(|end| expected < end)).then_some(len);
                        return Ok(FetchedSpan {
                            start: 0,
                            bytes,
                            total: response_total.or(inferred),
                        });
                    }
                    Some(_) => {
                        return Err(AppError::Media("unexpected media range start".to_owned()));
                    }
                    None if expected == 0 => {}
                    None => {
                        return Err(AppError::Media(
                            "missing content-range on partial media".to_owned(),
                        ));
                    }
                }
                accumulated.extend_from_slice(&bytes);
                cursor = cursor.saturating_add(bytes.len() as u64);
                if response_total.is_some() {
                    total = response_total;
                }
                if total.is_none() && end_exclusive.is_some_and(|end| cursor < end) {
                    // The server answered a bounded range with fewer bytes than
                    // requested: that is end-of-file.
                    total = Some(cursor);
                }
                if accumulated.is_empty() {
                    return Err(AppError::Empty);
                }
                return Ok(FetchedSpan {
                    start: base_start,
                    bytes: accumulated,
                    total,
                });
            }
            MediaFetch::Interrupted {
                status,
                bytes,
                resumed,
                ..
            } => {
                let mut progressed = false;
                if !bytes.is_empty() {
                    if status != 206 {
                        // A full 200 body interrupted mid-stream; resume from 0.
                        base_start = 0;
                        accumulated.clear();
                        accumulated.extend_from_slice(&bytes);
                        cursor = bytes.len() as u64;
                        progressed = true;
                    } else if (resumed || request_start == 0) && !bytes.is_empty() {
                        accumulated.extend_from_slice(&bytes);
                        cursor = cursor.saturating_add(bytes.len() as u64);
                        progressed = true;
                    }
                }
                if let Some(end) = end_exclusive
                    && cursor >= end
                    && !accumulated.is_empty()
                {
                    return Ok(FetchedSpan {
                        start: base_start,
                        bytes: accumulated,
                        total,
                    });
                }
                if attempts >= MAX_MEDIA_ATTEMPTS {
                    return Err(AppError::Network {
                        message: "media stream interrupted",
                    });
                }
                let delay_ms = if progressed {
                    10
                } else {
                    u64::from(attempts.min(3)) * 20
                };
                sleep_cancel(Duration::from_millis(delay_ms), cancelled).await;
            }
            MediaFetch::NetworkError { message, .. } => {
                if attempts >= MAX_MEDIA_ATTEMPTS {
                    return Err(AppError::Network { message });
                }
                let delay_ms = u64::from(attempts.min(3)) * 20;
                sleep_cancel(Duration::from_millis(delay_ms), cancelled).await;
            }
            MediaFetch::Cancelled { .. } => return Err(AppError::Cancelled),
            other => return Err(media_error(other)),
        }
    }
}

pub(crate) async fn sleep_cancel(delay: Duration, cancelled: &AtomicBool) {
    let deadline = tokio::time::Instant::now() + delay;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return;
        }
        let step = (deadline - now).min(Duration::from_millis(4));
        tokio::time::sleep(step).await;
    }
}

fn buffer_error(error: MediaError) -> AppError {
    AppError::Media(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;

    use tiktok_store::MediaCache;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use crate::{AnonymousClient, AppError, MediaService, MediaSource, media_cache_key};

    fn range_responder(
        fixture: Vec<u8>,
        cap: usize,
        requests: Arc<Mutex<Vec<String>>>,
    ) -> impl Fn(&Request) -> ResponseTemplate + Send + Sync + 'static {
        move |request: &Request| {
            let total = fixture.len();
            let header = request
                .headers
                .get("range")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("bytes=0-")
                .to_owned();
            requests.lock().expect("requests").push(header.clone());
            let Some(spec) = header.strip_prefix("bytes=") else {
                return ResponseTemplate::new(400);
            };
            let Some((start, end)) = spec.split_once('-') else {
                return ResponseTemplate::new(400);
            };
            let Ok(start) = start.parse::<usize>() else {
                return ResponseTemplate::new(400);
            };
            if start >= total {
                return ResponseTemplate::new(416);
            }
            let requested_end = if end.is_empty() {
                total - 1
            } else {
                end.parse::<usize>().unwrap_or(total - 1).min(total - 1)
            };
            let end = requested_end
                .min(start + cap.saturating_sub(1))
                .min(total - 1);
            ResponseTemplate::new(206)
                .insert_header("content-type", "video/mp4")
                .insert_header("content-range", format!("bytes {start}-{end}/{total}"))
                .set_body_bytes(fixture[start..=end].to_vec())
        }
    }

    fn temp_root(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "tiktok-app-stream-{name}-{}-{unique}",
            std::process::id()
        ))
    }

    fn fixture_bytes() -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/media/testh264_3s.mp4"),
        )
        .expect("mp4 fixture")
    }

    fn service(server: &MockServer, name: &str) -> (MediaService, Arc<Mutex<MediaCache>>) {
        let client =
            AnonymousClient::for_tests(server.uri().parse().expect("base"), None).expect("client");
        let cache = Arc::new(Mutex::new(
            MediaCache::open_in_memory(temp_root(name), 16 * 1024 * 1024).expect("cache"),
        ));
        (MediaService::new(client, Some(Arc::clone(&cache))), cache)
    }

    #[tokio::test]
    async fn open_stream_discovers_trailing_moov_then_pumps_chunks_to_complete() {
        let server = MockServer::start().await;
        let bytes = fixture_bytes();
        let total = bytes.len();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let cap = 64 * 1024;
        Mock::given(method("GET"))
            .and(path("/video.mp4"))
            .respond_with(range_responder(bytes.clone(), cap, Arc::clone(&requests)))
            .mount(&server)
            .await;

        let (service, cache) = service(&server, "pump");
        let cancelled = AtomicBool::new(false);
        let url = format!("{}/video.mp4", server.uri());
        let mut stream = service
            .open_stream("item-1", &url, 10, &cancelled)
            .await
            .expect("open stream");
        assert_eq!(stream.movie().duration_ms, 3066);
        assert_eq!(stream.total_len(), Some(total as u64));
        assert_eq!(stream.source(), MediaSource::Streaming);
        assert!(!stream.is_complete());
        // The metadata request never asks for the whole file; the tail moov is
        // fetched by a separate bounded Range request.
        let recorded = requests.lock().expect("requests").clone();
        assert_eq!(recorded[0], format!("bytes=0-{}", MEDIA_CHUNK_BYTES - 1));
        assert!(
            recorded
                .iter()
                .skip(1)
                .any(|header| header.starts_with("bytes=745206-")),
            "{recorded:?}"
        );
        assert!(!stream.buffer().covers(65536, 1).expect("covers"));
        let before_pumps = requests.lock().expect("requests").len();

        let mut pumps = 0;
        let cache_path = loop {
            pumps += 1;
            assert!(pumps <= 20, "pump did not finish");
            match stream.pump(&cancelled).await.expect("pump") {
                StreamPump::Fetched => assert!(!stream.buffer().is_empty()),
                StreamPump::Waiting => {
                    panic!("continuous download must not wait for a playback buffer threshold")
                }
                StreamPump::Complete { cache_path } => break cache_path,
                StreamPump::EndOfStream => panic!("unexpected end of stream before complete"),
            }
        };
        assert!(stream.is_complete());
        assert_eq!(stream.buffer().full_bytes().expect("full"), bytes);
        // Every pump requested the next contiguous chunk with no gaps or
        // wait-for-buffer pauses until the entire file was fetched.
        let recorded = requests.lock().expect("requests").clone();
        let pumped = &recorded[before_pumps..];
        let expected_starts: Vec<u64> = (1..=11).map(|step| step * cap as u64).collect();
        assert_eq!(pumped.len(), expected_starts.len(), "{pumped:?}");
        for (header, start) in pumped.iter().zip(expected_starts) {
            assert!(
                header.starts_with(&format!("bytes={start}-")),
                "{header:?} does not continue at {start}: {pumped:?}"
            );
        }
        let path = cache_path.expect("cache path");
        assert!(path.exists(), "{path:?}");
        let key = media_cache_key("item-1", &url).expect("key");
        let cached = cache.lock().expect("cache").get(&key, 20).expect("get");
        assert!(cached.is_some());
    }

    #[tokio::test]
    async fn seek_prioritizes_unbuffered_keyframe_then_fills_all_holes_and_cancels() {
        let server = MockServer::start().await;
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/media/testh264_seek.mp4"),
        )
        .expect("seek mp4 fixture");
        let cap = 96 * 1024;
        let requests = Arc::new(Mutex::new(Vec::new()));
        Mock::given(method("GET"))
            .and(path("/video.mp4"))
            .respond_with(range_responder(bytes.clone(), cap, Arc::clone(&requests)))
            .mount(&server)
            .await;

        let (service, _cache) = service(&server, "seek");
        let cancelled = AtomicBool::new(false);
        let url = format!("{}/video.mp4", server.uri());
        let mut stream = service
            .open_stream("item-2", &url, 10, &cancelled)
            .await
            .expect("open stream");

        // Let the continuous sequential download run for one chunk first.
        assert!(matches!(
            stream.pump(&cancelled).await.expect("first pump"),
            StreamPump::Fetched
        ));
        let sequential_frontier = stream.buffer().contiguous_end_from(0);
        assert_eq!(sequential_frontier, 2 * cap as u64);

        // Pick a keyframe strictly beyond everything buffered so far, leaving
        // an unbuffered hole between the prefix and the seek jump.
        let (index, sample) = stream
            .movie()
            .video
            .samples
            .iter()
            .enumerate()
            .find(|(_, sample)| {
                sample.keyframe
                    && sample.offset >= sequential_frontier
                    && !stream
                        .buffer()
                        .covers(sample.offset, sample.size as usize)
                        .expect("covers")
            })
            .map(|(index, sample)| (index, *sample))
            .expect("unbuffered keyframe");
        let target_ms = stream.movie().video_pts_ms(&sample).max(0) as u64;
        assert_eq!(stream.movie().video_keyframe_index_at(target_ms), index);

        let before_seek = requests.lock().expect("requests").len();
        stream.seek(target_ms, &cancelled).await.expect("seek");
        let recorded = requests.lock().expect("requests").clone();
        assert_eq!(recorded.len(), before_seek + 1);
        assert!(
            stream
                .buffer()
                .covers(sample.offset, sample.size as usize)
                .expect("covers"),
            "sample offset {} size {} not buffered; requests {:?}; buffered {} total {:?}",
            sample.offset,
            sample.size,
            recorded,
            stream.buffer().len(),
            stream.total_len()
        );
        assert!(
            recorded
                .last()
                .is_some_and(|header| header.starts_with(&format!("bytes={}-", sample.offset))),
            "{recorded:?}"
        );

        // Seeking inside the buffered prefix does not touch the network.
        let before = requests.lock().expect("requests").len();
        stream.seek(0, &cancelled).await.expect("buffered seek");
        assert_eq!(requests.lock().expect("requests").len(), before);

        // The seek jump never replaces the sequential fill: the next pumps
        // resume from the frontier before the seek and finish the whole file.
        let before_resume = requests.lock().expect("requests").len();
        let mut pumps = 0;
        let cache_path = loop {
            pumps += 1;
            assert!(pumps <= 100, "pump did not finish");
            match stream.pump(&cancelled).await.expect("pump") {
                StreamPump::Fetched => {}
                StreamPump::Waiting => {
                    panic!("continuous download must not wait for a playback buffer threshold")
                }
                StreamPump::Complete { cache_path } => break cache_path,
                StreamPump::EndOfStream => panic!("unexpected end of stream before complete"),
            }
        };
        let recorded = requests.lock().expect("requests").clone();
        let resumed = &recorded[before_resume..];
        assert!(
            resumed
                .first()
                .is_some_and(|header| header.starts_with(&format!("bytes={sequential_frontier}-"))),
            "{resumed:?}"
        );
        assert!(stream.is_complete());
        assert_eq!(stream.buffer().full_bytes().expect("full"), bytes);
        assert!(cache_path.is_some_and(|path| path.exists()));

        // A cancelled switch never issues another request.
        let before_cancel = requests.lock().expect("requests").len();
        cancelled.store(true, Ordering::Release);
        assert!(matches!(
            stream.pump(&cancelled).await,
            Err(AppError::Cancelled)
        ));
        assert!(matches!(
            stream.seek(target_ms, &cancelled).await,
            Err(AppError::Cancelled)
        ));
        assert_eq!(requests.lock().expect("requests").len(), before_cancel);
    }

    #[tokio::test]
    async fn terminal_http_and_bounded_network_retry_fail_honestly() {
        let server = MockServer::start().await;
        let forbidden = Arc::new(Mutex::new(Vec::new()));
        let hits = Arc::clone(&forbidden);
        Mock::given(method("GET"))
            .and(path("/expired.mp4"))
            .respond_with(move |_request: &Request| {
                hits.lock().expect("hits").push(1);
                ResponseTemplate::new(403).set_body_string("expired")
            })
            .mount(&server)
            .await;
        let (service, cache) = service(&server, "terminal");
        let cancelled = AtomicBool::new(false);
        let error = service
            .open_stream(
                "item-3",
                &format!("{}/expired.mp4", server.uri()),
                10,
                &cancelled,
            )
            .await
            .err()
            .expect("403 must fail");
        assert!(
            matches!(error, AppError::Transport { status: 403 }),
            "{error:?}"
        );
        assert_eq!(forbidden.lock().expect("hits").len(), 1);
        assert_eq!(
            cache.lock().expect("cache").usage().expect("usage").entries,
            0
        );

        // A socket that accepts then closes immediately causes network errors;
        // the stream retries only a bounded number of times.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("addr");
        let accepted = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let accept_count = Arc::clone(&accepted);
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        accept_count.fetch_add(1, Ordering::AcqRel);
                        drop(stream);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        let error = service
            .open_stream(
                "item-4",
                &format!("http://{addr}/video.mp4"),
                10,
                &cancelled,
            )
            .await
            .err()
            .expect("closed socket must fail");
        stop.store(true, Ordering::Release);
        handle.join().expect("accept thread");
        assert!(matches!(error, AppError::Network { .. }), "{error:?}");
        assert_eq!(
            accepted.load(Ordering::Acquire),
            MAX_MEDIA_ATTEMPTS as usize
        );
    }
}

//! Application services: the seam between transport, parsing and the UI.
//!
//! Phase 2 adds the anonymous HTTP/session layer, the real cover-thumbnail
//! pipeline with a SQLite + memory cache, read-only public comments, the
//! profile header, oEmbed and trending suggestions.
//!
//! The classification mapping is still the important part: a WAF challenge is
//! a documented `Blocked` value, a 429 is `RateLimited` with its hint, and a
//! transport failure is `Network` with a URL-free message. Nothing retries or
//! signs, and the UI owns no I/O.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use tiktok_core::{Availability, Barrier, Capability, CapabilityMap};
use tiktok_parser::{
    CommentPage, FeedPage, OEmbed, ParseError, ProfileHeader, SuggestionPage, parse_comments,
    parse_foryou_html, parse_oembed, parse_profile_html, parse_suggestions,
};
use tiktok_web::{
    AssetFetch, Fetch, HostPolicy, WebClient, comments_url, foryou_url, oembed_url, profile_url,
    replies_url, suggestions_url, web_origin,
};

pub use tiktok_store::{AssetRecord, Store, StoreError};
pub use tiktok_web::Url;

/// Meta key used to persist the anonymous identity the edge issued.
pub const ANONYMOUS_IDENTITY_META: &str = "anonymous-identity";

/// Decoded cover limits: more than enough for a CDN thumbnail, small enough
/// that a hostile image cannot allocate a huge buffer before failing.
pub const MAX_COVER_DIMENSION: u32 = 4096;
pub const MAX_COVER_PIXELS: u64 = 16_000_000;
pub const MAX_DECODE_ALLOC: u64 = 64 * 1024 * 1024;

/// Errors a service may return. Every variant is actionable in the UI.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("parse failed: {0}")]
    Parse(#[from] ParseError),
    #[error("i/o failed: {0}")]
    Io(String),
    #[error("capability {capability:?} is not available: {availability:?}")]
    Gated {
        capability: Capability,
        availability: Availability,
    },
    #[error("blocked by {}: {note}", barrier.id())]
    Blocked {
        barrier: Barrier,
        note: &'static str,
    },
    #[error("transport error (status {status})")]
    Transport { status: u16 },
    #[error("rate limited by the edge{}", retry_after.map(|s| format!(" (retry after {s}s)")).unwrap_or_default())]
    RateLimited { retry_after: Option<u64> },
    #[error("network error: {message}")]
    Network { message: &'static str },
    #[error("policy rejected the request: {0}")]
    Policy(String),
    #[error("image error: {0}")]
    Image(String),
    #[error("the edge returned an empty body")]
    Empty,
    #[error("response too large: {observed} bytes > {limit}")]
    TooLarge { observed: usize, limit: usize },
}

/// Open a persistent store at `path`.
pub fn open_store(path: impl AsRef<Path>) -> Result<Store, AppError> {
    Store::open(path).map_err(|error| AppError::Io(error.to_string()))
}

/// Open an in-memory store (tests/bench).
pub fn open_memory_store() -> Result<Store, AppError> {
    Store::open_in_memory().map_err(|error| AppError::Io(error.to_string()))
}

/// Read the persisted anonymous identity value, if any.
pub fn load_anonymous_identity(store: &Store) -> Option<String> {
    store
        .get_meta(ANONYMOUS_IDENTITY_META)
        .ok()
        .flatten()
        .filter(|value| !value.is_empty())
}

/// Persist the anonymous identity value the edge issued. Never logged.
pub fn save_anonymous_identity(store: &Store, value: &str) -> Result<(), AppError> {
    store
        .set_meta(ANONYMOUS_IDENTITY_META, value)
        .map_err(|error| AppError::Io(error.to_string()))
}

/// Turn a classified response into a body, or into the state the UI renders.
///
/// This is deliberately a free function: it has no client, no clock and no
/// retry counter, so the mapping is trivial to test.
pub fn page_body(fetch: Fetch) -> Result<String, AppError> {
    match fetch {
        Fetch::Ok { body, .. } => Ok(body),
        Fetch::Challenge { .. } => Err(AppError::Blocked {
            barrier: Barrier::WafChallenge,
            note: "the edge returned the JavaScript challenge; the client does not solve it",
        }),
        Fetch::RateLimited { retry_after, .. } => Err(AppError::RateLimited { retry_after }),
        Fetch::NetworkError { message, .. } => Err(AppError::Network { message }),
        Fetch::Empty { .. } => Err(AppError::Empty),
        Fetch::Http { status, .. } => Err(AppError::Transport { status }),
        Fetch::Redirect { status, .. } => Err(AppError::Transport { status }),
        Fetch::TooLarge {
            observed, limit, ..
        } => Err(AppError::TooLarge { observed, limit }),
    }
}

/// Turn a classified media GET into bytes plus its content type.
pub fn asset_body(fetch: AssetFetch) -> Result<(Option<String>, Vec<u8>), AppError> {
    match fetch {
        AssetFetch::Ok {
            content_type,
            bytes,
            ..
        } => Ok((content_type, bytes)),
        AssetFetch::Challenge { .. } => Err(AppError::Blocked {
            barrier: Barrier::WafChallenge,
            note: "the CDN edge returned the JavaScript challenge; the client does not solve it",
        }),
        AssetFetch::RateLimited { retry_after, .. } => Err(AppError::RateLimited { retry_after }),
        AssetFetch::NetworkError { message, .. } => Err(AppError::Network { message }),
        AssetFetch::Http { status, .. } => Err(AppError::Transport { status }),
        AssetFetch::Redirect { status, .. } => Err(AppError::Transport { status }),
        AssetFetch::Empty { .. } => Err(AppError::Empty),
        AssetFetch::TooLarge {
            observed, limit, ..
        } => Err(AppError::TooLarge { observed, limit }),
    }
}

fn policy_error() -> AppError {
    AppError::Policy("the request URL was rejected by the host policy".to_owned())
}

fn ensure_available(map: &dyn CapabilityMap, capability: Capability) -> Result<(), AppError> {
    let availability = map.availability(capability);
    if availability.is_available() {
        Ok(())
    } else {
        Err(AppError::Gated {
            capability,
            availability,
        })
    }
}

/// The anonymous HTTP client plus the persisted identity slot.
///
/// Cloning shares the underlying `WebClient` identity value and the store
/// handle, so a captured cookie is reused by every service in the process.
#[derive(Clone)]
pub struct AnonymousClient {
    web: WebClient,
    base: Url,
    store: Option<Arc<Mutex<Store>>>,
    saved_identity: Arc<Mutex<Option<String>>>,
}

impl AnonymousClient {
    /// The shipped client: TikTok hosts and CDNs only, HTTPS only.
    pub fn new(store: Option<Store>) -> Result<Self, AppError> {
        Self::build(HostPolicy::STRICT, web_origin(), store)
    }

    /// Test/loopback client pointed at `base` (a `wiremock` server URL).
    pub fn for_tests(base: Url, store: Option<Store>) -> Result<Self, AppError> {
        Self::build(HostPolicy::permitting_loopback(), base, store)
    }

    fn build(policy: HostPolicy, base: Url, store: Option<Store>) -> Result<Self, AppError> {
        let stored = store.as_ref().and_then(load_anonymous_identity);
        let web = WebClient::with_identity(policy, stored.clone())
            .map_err(|error| AppError::Policy(error.to_string()))?;
        Ok(Self {
            web,
            base,
            store: store.map(|store| Arc::new(Mutex::new(store))),
            saved_identity: Arc::new(Mutex::new(stored)),
        })
    }

    pub fn base(&self) -> &Url {
        &self.base
    }

    pub fn web(&self) -> &WebClient {
        &self.web
    }

    pub fn store(&self) -> Option<Arc<Mutex<Store>>> {
        self.store.clone()
    }

    /// The current anonymous identity value, if the edge issued one.
    pub fn identity(&self) -> Option<String> {
        self.web.identity()
    }

    /// GET a page/API URL, classified. The identity the edge set is persisted
    /// to the store (best effort) after every response.
    pub async fn get(&self, url: Url) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .get(url)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))?;
        self.persist_identity();
        Ok(fetch)
    }

    /// GET a media asset. Never attaches or captures the page identity.
    pub async fn get_asset(&self, url: Url) -> Result<AssetFetch, AppError> {
        self.web
            .get_asset(url)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))
    }

    fn persist_identity(&self) {
        let Some(store) = &self.store else {
            return;
        };
        let Some(current) = self.web.identity() else {
            return;
        };
        let mut saved = self
            .saved_identity
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if saved.as_deref() == Some(current.as_str()) {
            return;
        }
        if let Ok(store) = store.lock()
            && save_anonymous_identity(&store, &current).is_ok()
        {
            *saved = Some(current);
        }
    }
}

/// A source of one feed page. Fakeable without a socket.
pub trait FeedSource: Send + Sync {
    fn load(&self) -> Result<FeedPage, AppError>;
}

/// A feed source backed by a saved HTML page. Read-only by design.
#[derive(Debug, Clone)]
pub struct FixtureFeed {
    path: PathBuf,
}

impl FixtureFeed {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl FeedSource for FixtureFeed {
    fn load(&self) -> Result<FeedPage, AppError> {
        let html = std::fs::read_to_string(&self.path)
            .map_err(|error| AppError::Io(format!("{}: {error}", self.path.display())))?;
        Ok(parse_foryou_html(&html)?)
    }
}

/// The feed service. It asks the capability map before touching the source, so
/// a build that marks `FeedSample` unavailable cannot accidentally fetch.
pub struct FeedService {
    source: Box<dyn FeedSource>,
    map: Box<dyn CapabilityMap>,
}

impl FeedService {
    pub fn new(source: Box<dyn FeedSource>, map: Box<dyn CapabilityMap>) -> Self {
        Self { source, map }
    }

    pub fn load(&self) -> Result<FeedPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::FeedSample)?;
        self.source.load()
    }
}

/// The live `/foryou` service.
pub struct LiveFeedService {
    client: AnonymousClient,
    map: Box<dyn CapabilityMap>,
}

impl LiveFeedService {
    pub fn new(client: AnonymousClient, map: Box<dyn CapabilityMap>) -> Self {
        Self { client, map }
    }

    pub async fn load(&self) -> Result<FeedPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::FeedSample)?;
        let url = foryou_url(self.client.base()).map_err(|_| policy_error())?;
        let fetch = self.client.get(url).await?;
        let body = page_body(fetch)?;
        Ok(parse_foryou_html(&body)?)
    }
}

/// Read-only public comments and replies for the active item.
pub struct CommentService {
    client: AnonymousClient,
    map: Box<dyn CapabilityMap>,
}

impl CommentService {
    pub fn new(client: AnonymousClient, map: Box<dyn CapabilityMap>) -> Self {
        Self { client, map }
    }

    pub async fn load_page(
        &self,
        aweme_id: &str,
        cursor: Option<u64>,
    ) -> Result<CommentPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::Comments)?;
        let url = comments_url(self.client.base(), aweme_id, cursor).map_err(|_| policy_error())?;
        let fetch = self.client.get(url).await?;
        let body = page_body(fetch)?;
        Ok(parse_comments(&body)?)
    }

    pub async fn load_replies(
        &self,
        aweme_id: &str,
        comment_id: &str,
        cursor: Option<u64>,
    ) -> Result<CommentPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::Replies)?;
        let url = replies_url(self.client.base(), aweme_id, comment_id, cursor)
            .map_err(|_| policy_error())?;
        let fetch = self.client.get(url).await?;
        let body = page_body(fetch)?;
        Ok(parse_comments(&body)?)
    }
}

/// Decoded RGBA pixels for one cover image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedPoster {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Lowercase SHA-256 hex of a URL. Used as the content-cache key; the raw URL
/// still has to match nothing secret and the hash is stable across runs.
pub fn sha256_hex(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Decode an encoded cover with dimension, pixel and allocation limits.
pub fn decode_cover(bytes: &[u8]) -> Result<DecodedPoster, AppError> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| AppError::Image(format!("cover format: {error}")))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_COVER_DIMENSION);
    limits.max_image_height = Some(MAX_COVER_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    let dynamic = reader
        .decode()
        .map_err(|error| AppError::Image(format!("cover decode failed: {error}")))?;
    let width = dynamic.width();
    let height = dynamic.height();
    if width == 0
        || height == 0
        || width > MAX_COVER_DIMENSION
        || height > MAX_COVER_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_COVER_PIXELS
    {
        return Err(AppError::Image("cover dimensions out of range".to_owned()));
    }
    let rgba = dynamic.to_rgba8().into_raw();
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected {
        return Err(AppError::Image(
            "cover pixel buffer is truncated".to_owned(),
        ));
    }
    Ok(DecodedPoster {
        width: width as usize,
        height: height as usize,
        rgba,
    })
}

/// Fetch, decode and cache cover thumbnails. Repeats hit the memory map, then
/// the SQLite asset cache, and never contact the network again.
pub struct ThumbnailService {
    client: AnonymousClient,
    store: Option<Arc<Mutex<Store>>>,
    memory: Mutex<HashMap<String, DecodedPoster>>,
}

impl ThumbnailService {
    pub fn new(client: AnonymousClient) -> Self {
        let store = client.store();
        Self {
            client,
            store,
            memory: Mutex::new(HashMap::new()),
        }
    }

    /// Number of entries in the in-process decoded-poster cache (tests).
    pub fn memory_len(&self) -> usize {
        self.memory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    pub async fn fetch_cover(&self, url: &str, fetched_at: u64) -> Result<DecodedPoster, AppError> {
        let key = sha256_hex(url);
        if let Some(poster) = self
            .memory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .cloned()
        {
            return Ok(poster);
        }

        if let Some(store) = &self.store
            && let Some(asset) = store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get_asset(&key)
                .ok()
                .flatten()
            && let Ok(poster) = decode_cover(&asset.bytes)
        {
            self.remember(key, poster.clone());
            return Ok(poster);
        }

        let parsed = Url::parse(url).map_err(|_| policy_error())?;
        let fetch = self.client.get_asset(parsed).await?;
        let (content_type, bytes) = asset_body(fetch)?;
        if let Some(content_type) = content_type.as_deref() {
            let lower = content_type.to_ascii_lowercase();
            if !lower.starts_with("image/") {
                return Err(AppError::Image(format!(
                    "unexpected cover content type: {content_type}"
                )));
            }
        }
        let poster = decode_cover(&bytes)?;

        if let Some(store) = &self.store {
            let record = AssetRecord {
                url_hash: key.clone(),
                url: url.to_owned(),
                kind: "cover".to_owned(),
                content_type,
                bytes,
                fetched_at,
                expires_at: None,
            };
            let _ = store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .put_asset(&record);
        }
        self.remember(key, poster.clone());
        Ok(poster)
    }

    fn remember(&self, key: String, poster: DecodedPoster) {
        self.memory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key, poster);
    }
}

/// The public SSR profile header (`/@handle`). The `ProfileMetadata` capability
/// stays gated in the map because the JSON detail route is rate-controlled;
/// this service only reads the public server-rendered header.
pub struct ProfileService {
    client: AnonymousClient,
}

impl ProfileService {
    pub fn new(client: AnonymousClient) -> Self {
        Self { client }
    }

    pub async fn load_header(&self, handle: &str) -> Result<ProfileHeader, AppError> {
        let url = profile_url(self.client.base(), handle).map_err(|_| policy_error())?;
        let fetch = self.client.get(url).await?;
        let body = page_body(fetch)?;
        Ok(parse_profile_html(&body)?)
    }
}

/// Trending search suggestions (`/api/search/suggest/guide/`). The public
/// route ignores the keyword, so results are labelled "Trending".
pub struct SuggestService {
    client: AnonymousClient,
    map: Box<dyn CapabilityMap>,
}

impl SuggestService {
    pub fn new(client: AnonymousClient, map: Box<dyn CapabilityMap>) -> Self {
        Self { client, map }
    }

    pub async fn load(&self, keyword: &str) -> Result<SuggestionPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::SearchSuggestions)?;
        let url = suggestions_url(self.client.base(), keyword).map_err(|_| policy_error())?;
        let fetch = self.client.get(url).await?;
        let body = page_body(fetch)?;
        Ok(parse_suggestions(&body)?)
    }
}

/// oEmbed metadata (`/oembed?url=`).
pub struct OEmbedService {
    client: AnonymousClient,
    map: Box<dyn CapabilityMap>,
}

impl OEmbedService {
    pub fn new(client: AnonymousClient, map: Box<dyn CapabilityMap>) -> Self {
        Self { client, map }
    }

    pub async fn load(&self, target: &Url) -> Result<OEmbed, AppError> {
        ensure_available(self.map.as_ref(), Capability::OEmbed)?;
        let url = oembed_url(self.client.base(), target).map_err(|_| policy_error())?;
        let fetch = self.client.get(url).await?;
        let body = page_body(fetch)?;
        Ok(parse_oembed(&body)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiktok_core::DefaultCapabilityMap;

    fn fixture_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/web")
            .join(name)
    }

    struct BrokenSource;

    impl FeedSource for BrokenSource {
        fn load(&self) -> Result<FeedPage, AppError> {
            Err(AppError::Io("synthetic failure".to_owned()))
        }
    }

    struct ClosedMap;

    impl CapabilityMap for ClosedMap {
        fn availability(&self, _capability: Capability) -> Availability {
            Availability::Unavailable("closed for this test")
        }
    }

    #[test]
    fn the_fixture_source_returns_the_two_real_items() {
        let service = FeedService::new(
            Box::new(FixtureFeed::new(fixture_path("foryou.body.txt"))),
            Box::new(DefaultCapabilityMap),
        );
        let page = service.load().expect("feed");
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].video.duration, 6);
    }

    #[test]
    fn a_closed_capability_never_touches_the_source() {
        let service = FeedService::new(Box::new(BrokenSource), Box::new(ClosedMap));
        match service.load() {
            Err(AppError::Gated { capability, .. }) => {
                assert_eq!(capability, Capability::FeedSample);
            }
            other => panic!("expected Gated, got {other:?}"),
        }
    }

    #[test]
    fn a_source_error_is_propagated_unchanged() {
        let service = FeedService::new(Box::new(BrokenSource), Box::new(DefaultCapabilityMap));
        assert!(matches!(service.load(), Err(AppError::Io(_))));
    }

    #[test]
    fn a_challenge_becomes_a_documented_block_not_a_retry() {
        let outcome = page_body(Fetch::Challenge {
            url: "https://www.tiktok.com/foryou".parse().expect("url"),
            bytes: 1_462,
        });
        match outcome {
            Err(AppError::Blocked { barrier, .. }) => {
                assert_eq!(barrier, Barrier::WafChallenge);
                assert_eq!(barrier.id(), "B1");
            }
            other => panic!("expected Blocked, got {other:?}"),
        }
    }

    #[test]
    fn every_non_page_outcome_has_its_own_error() {
        let url: Url = "https://www.tiktok.com/foryou".parse().expect("url");
        assert!(matches!(
            page_body(Fetch::Empty {
                url: url.clone(),
                status: 200
            }),
            Err(AppError::Empty)
        ));
        assert!(matches!(
            page_body(Fetch::Http {
                url: url.clone(),
                status: 500
            }),
            Err(AppError::Transport { status: 500 })
        ));
        assert!(matches!(
            page_body(Fetch::Redirect {
                url: url.clone(),
                status: 302,
                location: None
            }),
            Err(AppError::Transport { status: 302 })
        ));
        assert!(matches!(
            page_body(Fetch::RateLimited {
                url: url.clone(),
                status: 429,
                retry_after: Some(60)
            }),
            Err(AppError::RateLimited {
                retry_after: Some(60)
            })
        ));
        assert!(matches!(
            page_body(Fetch::NetworkError {
                url: url.clone(),
                message: "connection failed"
            }),
            Err(AppError::Network {
                message: "connection failed"
            })
        ));
        assert!(matches!(
            page_body(Fetch::TooLarge {
                url,
                limit: 8,
                observed: 9
            }),
            Err(AppError::TooLarge {
                observed: 9,
                limit: 8
            })
        ));
    }

    #[test]
    fn a_page_body_is_returned_verbatim() {
        let url = "https://www.tiktok.com/foryou".parse().expect("url");
        let body = page_body(Fetch::Ok {
            url,
            status: 200,
            body: "<html></html>".to_owned(),
        })
        .expect("page");
        assert_eq!(body, "<html></html>");
    }

    #[test]
    fn asset_outcomes_map_to_the_same_error_states() {
        let url: Url = "https://p16.tiktokcdn.com/a.jpg".parse().expect("url");
        let (content_type, bytes) = asset_body(AssetFetch::Ok {
            url: url.clone(),
            status: 200,
            content_type: Some("image/png".to_owned()),
            bytes: vec![1, 2, 3],
        })
        .expect("asset");
        assert_eq!(content_type.as_deref(), Some("image/png"));
        assert_eq!(bytes, vec![1, 2, 3]);

        assert!(matches!(
            asset_body(AssetFetch::Challenge {
                url: url.clone(),
                bytes: 1_462
            }),
            Err(AppError::Blocked {
                barrier: Barrier::WafChallenge,
                ..
            })
        ));
        assert!(matches!(
            asset_body(AssetFetch::RateLimited {
                url: url.clone(),
                status: 429,
                retry_after: Some(5)
            }),
            Err(AppError::RateLimited {
                retry_after: Some(5)
            })
        ));
        assert!(matches!(
            asset_body(AssetFetch::Http {
                url: url.clone(),
                status: 404
            }),
            Err(AppError::Transport { status: 404 })
        ));
        assert!(matches!(
            asset_body(AssetFetch::NetworkError {
                url: url.clone(),
                message: "connection failed"
            }),
            Err(AppError::Network { .. })
        ));
        assert!(matches!(
            asset_body(AssetFetch::TooLarge {
                url,
                limit: 4,
                observed: 5
            }),
            Err(AppError::TooLarge { .. })
        ));
    }

    #[test]
    fn cover_fixture_decodes_to_rgba() {
        let bytes = std::fs::read(fixture_path("thumb_sample.png")).expect("png fixture");
        let poster = decode_cover(&bytes).expect("decode");
        assert_eq!(poster.width, 4);
        assert_eq!(poster.height, 4);
        assert_eq!(poster.rgba.len(), 4 * 4 * 4);
        // The fixture is a solid warm colour.
        assert!(poster.rgba[0] > 200);
        assert!(poster.rgba[1] < 140);
        // Garbage is an image error, never a panic.
        assert!(matches!(
            decode_cover(b"not an image"),
            Err(AppError::Image(_))
        ));
    }

    #[test]
    fn url_hashing_is_stable_sha256_hex() {
        let a = sha256_hex("https://www.tiktok.com/foryou");
        let b = sha256_hex("https://www.tiktok.com/foryou");
        let c = sha256_hex("https://www.tiktok.com/@tiktok");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 64);
        assert!(
            a.chars()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
        );
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}

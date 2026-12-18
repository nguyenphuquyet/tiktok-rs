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

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use tiktok_core::{Availability, Barrier, Capability, CapabilityMap};
use tiktok_media::Movie;
use tiktok_parser::{
    CommentPage, FeedPage, Item, OEmbed, ParseError, ProfileHeader, SearchPage, SuggestionPage,
    parse_comments, parse_feed_json, parse_foryou_html, parse_oembed, parse_profile_html,
    parse_profile_json, parse_search, parse_suggestions,
};
use tiktok_web::{
    AssetFetch, Fetch, HostPolicy, MediaFetch, MediaLimits, WebClient, collect_url,
    comment_publish_url, comments_url, follow_url, following_feed_url, foryou_url, like_url,
    oembed_url, post_list_url, profile_detail_url, profile_url, replies_url, search_url,
    suggestions_url, web_origin,
};

pub mod stream;

pub use stream::{MEDIA_CHUNK_BYTES, MediaStream, StreamPump};
pub use tiktok_store::{
    AssetRecord, CachedMedia, LibraryItemRecord, MediaCache, MediaCacheUsage, MediaEntryRecord,
    MediaWrite, SessionCookie, Store, StoreError,
};
pub use tiktok_web::Url;

/// Media fetches are retried at most this many times, and only to resume an
/// interrupted stream with `Range`. A challenge, 403 or invalid container is
/// terminal and never retried.
pub const MAX_MEDIA_ATTEMPTS: u32 = 3;

/// Meta key used to persist the anonymous identity the edge issued.
pub const ANONYMOUS_IDENTITY_META: &str = "anonymous-identity";

/// Meta marker written when an authenticated WebView session is persisted and
/// removed by sign-out.
pub const AUTH_SESSION_META: &str = "auth-session";

/// Maximum size of a persisted authenticated cookie header.
const MAX_SESSION_HEADER_BYTES: usize = 12 * 1024;

/// Maximum comment length accepted by the publish route.
pub const MAX_COMMENT_CHARS: usize = 2400;

/// Maximum upload size accepted by the web uploader (500 MiB).
pub const MAX_UPLOAD_BYTES: usize = 500 * 1024 * 1024;

/// Number of items requested per signed For You pagination call.
const FEED_PAGE_COUNT: u32 = 12;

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
    #[error("media is not a playable container: {0}")]
    Media(String),
    #[error("media cache failed: {0}")]
    Cache(String),
    #[error("media request was cancelled")]
    Cancelled,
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

fn require_signed_in(client: &AnonymousClient) -> Result<(), AppError> {
    if client.is_signed_in() {
        Ok(())
    } else {
        Err(AppError::Blocked {
            barrier: Barrier::Authentication,
            note: "sign in with the isolated TikTok window to use this surface",
        })
    }
}

fn filter_fresh(page: FeedPage, seen_ids: &HashSet<String>) -> FeedMore {
    let mut seen: HashSet<String> = seen_ids.clone();
    let mut items = Vec::new();
    let mut fresh_all = false;
    for item in page.items {
        if item.id.is_empty() {
            continue;
        }
        if seen.insert(item.id.clone()) {
            fresh_all = true;
            items.push(item);
        }
    }
    let has_more = fresh_all && page.has_more.unwrap_or(true);
    FeedMore { items, has_more }
}

fn mutation_body(fetch: Fetch) -> Result<String, AppError> {
    let body = page_body(fetch)?;
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body)
        && let Some(code) = value.get("status_code").and_then(|code| code.as_i64())
        && code != 0
    {
        return Err(AppError::Policy(format!(
            "mutation rejected (status_code={code})"
        )));
    }
    Ok(body)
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
    /// In-memory pagination cursor for the signed For You endpoint. It is never
    /// persisted; a fresh process restarts at the first page.
    feed_cursor: Arc<Mutex<Option<u64>>>,
    /// In-memory pagination cursor for the authenticated Following feed.
    following_cursor: Arc<Mutex<Option<u64>>>,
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
        let session_header = store
            .as_ref()
            .and_then(|store| store.session_cookie_header().ok().flatten())
            .filter(|header| header.len() <= MAX_SESSION_HEADER_BYTES);
        let web = WebClient::with_identity(policy, stored.clone())
            .map_err(|error| AppError::Policy(error.to_string()))?;
        if let Some(header) = session_header {
            web.set_auth_cookie(Some(header))
                .map_err(|error| AppError::Policy(error.to_string()))?;
        }
        Ok(Self {
            web,
            base,
            store: store.map(|store| Arc::new(Mutex::new(store))),
            saved_identity: Arc::new(Mutex::new(stored)),
            feed_cursor: Arc::new(Mutex::new(None)),
            following_cursor: Arc::new(Mutex::new(None)),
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

    /// The persisted/installed authenticated cookie header, if any.
    pub fn auth_cookie(&self) -> Option<String> {
        self.web.auth_cookie()
    }

    /// True when an authenticated TikTok session is installed.
    pub fn is_signed_in(&self) -> bool {
        self.web.has_auth_session()
    }

    /// The CSRF token paired with the authenticated session.
    pub fn csrf_token(&self) -> Option<String> {
        self.web.csrf_token()
    }

    /// Persist the authenticated cookies captured by the isolated WebView
    /// window and install the merged header in memory. Replaces the previous
    /// cookie set atomically in SQLite.
    pub fn save_session_cookies(&self, cookies: &[SessionCookie]) -> Result<(), AppError> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| AppError::Io("session store unavailable".to_owned()))?;
        let mut guard = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cookies.is_empty() {
            guard
                .clear_session_cookies()
                .map_err(|error| AppError::Io(error.to_string()))?;
            guard
                .set_meta(AUTH_SESSION_META, "0")
                .map_err(|error| AppError::Io(error.to_string()))?;
            self.web
                .set_auth_cookie(None)
                .map_err(|error| AppError::Policy(error.to_string()))?;
            return Ok(());
        }
        guard
            .put_session_cookies(cookies)
            .map_err(|error| AppError::Io(error.to_string()))?;
        let header = guard
            .session_cookie_header()
            .map_err(|error| AppError::Io(error.to_string()))?
            .ok_or_else(|| AppError::Io("session cookie header unavailable".to_owned()))?;
        if header.len() > MAX_SESSION_HEADER_BYTES {
            let _ = guard.clear_session_cookies();
            let _ = guard.set_meta(AUTH_SESSION_META, "0");
            return Err(AppError::Policy(
                "session cookie header is too large".to_owned(),
            ));
        }
        self.web
            .set_auth_cookie(Some(header))
            .map_err(|error| AppError::Policy(error.to_string()))?;
        guard
            .set_meta(AUTH_SESSION_META, "1")
            .map_err(|error| AppError::Io(error.to_string()))?;
        *self
            .following_cursor
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        Ok(())
    }

    /// Install an authenticated cookie header directly (used by tests and
    /// lightweight callers that already hold a validated cookie string).
    pub fn set_session_cookie_header(&self, header: Option<&str>) -> Result<(), AppError> {
        let Some(header) = header.map(str::trim).filter(|header| !header.is_empty()) else {
            self.sign_out()?;
            return Ok(());
        };
        if header.len() > MAX_SESSION_HEADER_BYTES {
            return Err(AppError::Policy(
                "session cookie header is too large".to_owned(),
            ));
        }
        let mut cookies = Vec::new();
        for part in header.split(';') {
            let Some((name, value)) = part.trim().split_once('=') else {
                continue;
            };
            let name = name.trim();
            let value = value.trim();
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic()) {
                continue;
            }
            cookies.push(SessionCookie {
                name: name.to_owned(),
                value: value.to_owned(),
                domain: ".tiktok.com".to_owned(),
                path: "/".to_owned(),
                secure: true,
                http_only: true,
                expires_at: None,
            });
        }
        if cookies.is_empty() {
            return Err(AppError::Policy(
                "session cookie header is invalid".to_owned(),
            ));
        }
        if self.store.is_some() {
            self.save_session_cookies(&cookies)
        } else {
            self.web
                .set_auth_cookie(Some(header.to_owned()))
                .map_err(|error| AppError::Policy(error.to_string()))
        }
    }

    /// Clear the persisted and in-memory authenticated session, returning the
    /// app to anonymous mode without discarding the anonymous identity.
    pub fn sign_out(&self) -> Result<u64, AppError> {
        let cleared = if let Some(store) = &self.store {
            let mut guard = store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let count = guard
                .clear_session_cookies()
                .map_err(|error| AppError::Io(error.to_string()))?;
            guard
                .set_meta(AUTH_SESSION_META, "0")
                .map_err(|error| AppError::Io(error.to_string()))?;
            count
        } else {
            0
        };
        self.web
            .set_auth_cookie(None)
            .map_err(|error| AppError::Policy(error.to_string()))?;
        *self
            .following_cursor
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        Ok(cleared)
    }

    /// Sign and GET an authenticated/attested API URL.
    pub async fn signed_get(&self, url: Url, referer: &str) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .signed_get(&self.base, url, referer)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))?;
        self.persist_identity();
        Ok(fetch)
    }

    /// Sign and POST a form-encoded mutation with the session + CSRF token.
    pub async fn signed_post_form(
        &self,
        url: Url,
        body: &str,
        referer: &str,
    ) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .signed_post_form(&self.base, url, body, referer)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))?;
        self.persist_identity();
        Ok(fetch)
    }

    /// Sign and POST a JSON body (upload project post).
    pub async fn signed_post_json(
        &self,
        url: Url,
        body: &str,
        referer: &str,
    ) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .signed_post_json(&self.base, url, body, referer)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))?;
        self.persist_identity();
        Ok(fetch)
    }

    /// POST with the authenticated cookie but without request attestation
    /// (the upload project/auth endpoints use their own tokens).
    pub async fn post_with_session(
        &self,
        url: Url,
        body: &str,
        content_type: &str,
        referer: &str,
    ) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .post_with_session(url, body, content_type, referer)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))?;
        self.persist_identity();
        Ok(fetch)
    }

    /// GET with the authenticated cookie but without request attestation.
    pub async fn get_with_session(&self, url: Url, referer: &str) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .get_with_session(url, referer)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))?;
        self.persist_identity();
        Ok(fetch)
    }

    /// GET with the authenticated cookie and extra service headers.
    pub async fn get_with_session_extra(
        &self,
        url: Url,
        referer: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .get_with_session_extra(url, referer, extra_headers)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))?;
        self.persist_identity();
        Ok(fetch)
    }

    /// POST with the authenticated cookie and extra service headers.
    pub async fn post_with_session_extra(
        &self,
        url: Url,
        body: &str,
        content_type: &str,
        referer: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .post_with_session_extra(url, body, content_type, referer, extra_headers)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))?;
        self.persist_identity();
        Ok(fetch)
    }

    /// POST raw bytes to a media/upload host with explicit headers and no
    /// cookie jar (upload nodes authorize with their own token).
    pub async fn post_raw(
        &self,
        url: Url,
        body: Vec<u8>,
        headers: &[(&str, &str)],
    ) -> Result<Fetch, AppError> {
        self.web
            .post_raw(url, body, headers)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))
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

    /// Current in-memory For You pagination cursor, if a page has been loaded.
    pub fn feed_cursor(&self) -> Option<u64> {
        *self
            .feed_cursor
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Update the in-memory For You pagination cursor.
    pub fn set_feed_cursor(&self, cursor: Option<u64>) {
        *self
            .feed_cursor
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = cursor;
    }

    /// Current in-memory Following pagination cursor.
    pub fn following_cursor(&self) -> Option<u64> {
        *self
            .following_cursor
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Update the in-memory Following pagination cursor.
    pub fn set_following_cursor(&self, cursor: Option<u64>) {
        *self
            .following_cursor
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = cursor;
    }

    /// Fetch one page of the anonymous For You feed through the signed POST
    /// endpoint. The page SDK attestation runs inside the web client.
    pub async fn signed_feed_page(
        &self,
        cursor: Option<u64>,
        count: u32,
    ) -> Result<Fetch, AppError> {
        let fetch = self
            .web
            .signed_feed_page(&self.base, cursor, count)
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

    /// Bounded media GET with `Range` resume and cooperative cancellation.
    /// Like [`Self::get_asset`], it never carries the page identity.
    pub async fn get_media(
        &self,
        url: Url,
        resume_from: u64,
        limits: MediaLimits,
        cancelled: &AtomicBool,
    ) -> Result<MediaFetch, AppError> {
        self.web
            .get_media(url, resume_from, limits, cancelled)
            .await
            .map_err(|error| AppError::Policy(error.to_string()))
    }

    /// Bounded media GET for an explicit byte span `[start, end_exclusive)`.
    pub async fn get_media_range(
        &self,
        url: Url,
        start: u64,
        end_exclusive: Option<u64>,
        limits: MediaLimits,
        cancelled: &AtomicBool,
    ) -> Result<MediaFetch, AppError> {
        self.web
            .get_media_range(url, start, end_exclusive, limits, cancelled)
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

/// One load-more attempt for the live feed: only items whose id has not been
/// seen before, plus whether the page suggests further fetches may yield more.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedMore {
    pub items: Vec<Item>,
    pub has_more: bool,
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

    /// Load the first feed page. The public SSR page is tried first; when its
    /// hydration island is missing, malformed, or no longer carries the For You
    /// scope (or it yields no items), fall back to the signed recommend API so
    /// the app still starts with a full page instead of surfacing a parse error.
    pub async fn load(&self) -> Result<FeedPage, AppError> {
        match self.fetch_page().await {
            Ok(page) if !page.items.is_empty() => Ok(page),
            Ok(_) | Err(AppError::Parse(_)) => {
                let page = self.fetch_signed_page(None).await?;
                let cursor = page.cursor.or(Some(page.items.len() as u64));
                self.client.set_feed_cursor(cursor);
                Ok(page)
            }
            Err(error) => Err(error),
        }
    }

    /// Extend the feed through TikTok's signed For You pagination endpoint.
    /// Items already seen are filtered out by `item.id` and duplicates within
    /// the page are dropped too. The cursor advances in memory after each page
    /// so repeated "load more" calls append fresh videos. A WAF challenge still
    /// surfaces as `AppError::Blocked { barrier: WafChallenge }`.
    pub async fn load_more(&self, seen_ids: &HashSet<String>) -> Result<FeedMore, AppError> {
        ensure_available(self.map.as_ref(), Capability::FeedPagination)?;
        let cursor = self.client.feed_cursor();
        let page = self.fetch_signed_page(cursor).await?;
        let count = page.items.len() as u64;
        let next_cursor = page
            .cursor
            .or(Some(cursor.unwrap_or(0).saturating_add(count)));
        self.client.set_feed_cursor(next_cursor);
        let mut seen: HashSet<String> = seen_ids.clone();
        let mut items = Vec::new();
        let mut fresh_all = false;
        for item in page.items {
            if item.id.is_empty() {
                continue;
            }
            if seen.insert(item.id.clone()) {
                fresh_all = true;
                items.push(item);
            }
        }
        let has_more = fresh_all && page.has_more.unwrap_or(true);
        Ok(FeedMore { items, has_more })
    }

    /// Load the first authenticated Following page (`/api/following/item_list/`).
    pub async fn load_following(&self) -> Result<FeedPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::FollowingFeed)?;
        require_signed_in(&self.client)?;
        let page = self.fetch_following_page(None).await?;
        let cursor = page.cursor.or(Some(page.items.len() as u64));
        self.client.set_following_cursor(cursor);
        Ok(page)
    }

    /// Extend the authenticated Following feed, filtering already seen ids.
    pub async fn load_following_more(
        &self,
        seen_ids: &HashSet<String>,
    ) -> Result<FeedMore, AppError> {
        ensure_available(self.map.as_ref(), Capability::FollowingFeed)?;
        require_signed_in(&self.client)?;
        let cursor = self.client.following_cursor();
        let page = self.fetch_following_page(cursor).await?;
        let count = page.items.len() as u64;
        let next_cursor = page
            .cursor
            .or(Some(cursor.unwrap_or(0).saturating_add(count)));
        self.client.set_following_cursor(next_cursor);
        Ok(filter_fresh(page, seen_ids))
    }

    async fn fetch_following_page(&self, cursor: Option<u64>) -> Result<FeedPage, AppError> {
        let url = following_feed_url(self.client.base(), cursor, FEED_PAGE_COUNT)
            .map_err(|_| policy_error())?;
        let fetch = self
            .client
            .signed_get(url, "https://www.tiktok.com/following")
            .await?;
        let body = page_body(fetch)?;
        Ok(parse_feed_json(&body)?)
    }

    async fn fetch_signed_page(&self, cursor: Option<u64>) -> Result<FeedPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::FeedPagination)?;
        let fetch = self
            .client
            .signed_feed_page(cursor, FEED_PAGE_COUNT)
            .await?;
        let body = page_body(fetch)?;
        Ok(parse_feed_json(&body)?)
    }

    async fn fetch_page(&self) -> Result<FeedPage, AppError> {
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

/// Decoded RGBA poster cache caps. A 1080x1920 poster is ~8 MiB, so the byte
/// budget bounds the steady-state memory far tighter than the entry count.
const POSTER_MEMORY_ENTRIES: usize = 64;
const POSTER_MEMORY_BYTES: usize = 32 * 1024 * 1024;

/// Bounded LRU cache of decoded posters, ordered by last use.
#[derive(Default)]
struct PosterMemory {
    entries: HashMap<String, DecodedPoster>,
    order: VecDeque<String>,
    bytes: usize,
}

impl PosterMemory {
    fn get(&mut self, key: &str) -> Option<DecodedPoster> {
        let poster = self.entries.get(key)?.clone();
        self.touch(key);
        Some(poster)
    }

    fn touch(&mut self, key: &str) {
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            self.order.remove(position);
        }
        self.order.push_back(key.to_owned());
    }

    fn insert(&mut self, key: String, poster: DecodedPoster) {
        let size = poster.rgba.len();
        if size > POSTER_MEMORY_BYTES {
            return;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(previous.rgba.len());
            if let Some(position) = self.order.iter().position(|entry| entry == &key) {
                self.order.remove(position);
            }
        }
        self.entries.insert(key.clone(), poster);
        self.order.push_back(key);
        self.bytes += size;
        while self.entries.len() > POSTER_MEMORY_ENTRIES || self.bytes > POSTER_MEMORY_BYTES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted.rgba.len());
            }
        }
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Fetch, decode and cache cover thumbnails. Repeats hit the memory map, then
/// the SQLite asset cache, and never contact the network again.
pub struct ThumbnailService {
    client: AnonymousClient,
    store: Option<Arc<Mutex<Store>>>,
    memory: Mutex<PosterMemory>,
}

impl ThumbnailService {
    pub fn new(client: AnonymousClient) -> Self {
        let store = client.store();
        Self {
            client,
            store,
            memory: Mutex::new(PosterMemory::default()),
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

/// Where the active clip's bytes came from. The UI renders a localized chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaSource {
    /// Fetched from the allow-listed CDN during this session.
    Streaming,
    /// Read from the bounded on-disk cache.
    Cached,
}

impl MediaSource {
    pub fn tag(self) -> &'static str {
        match self {
            MediaSource::Streaming => "streaming",
            MediaSource::Cached => "cached",
        }
    }
}

/// One resolved media payload for a feed item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPayload {
    pub item_id: String,
    pub source: MediaSource,
    pub bytes: Vec<u8>,
    /// Set when the bytes were also written to the disk cache.
    pub cache_path: Option<PathBuf>,
}

impl MediaPayload {
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

/// Cache key: SHA-256 of item id + CDN host + path. The query string carries
/// expiring signatures and is deliberately excluded, so a refreshed URL for the
/// same clip still hits the same entry.
pub fn media_cache_key(item_id: &str, url: &str) -> Option<String> {
    let item_id = item_id.trim();
    if item_id.is_empty() || item_id.len() > 128 {
        return None;
    }
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    Some(sha256_hex(&format!(
        "{}\n{}\n{}",
        item_id,
        host,
        parsed.path()
    )))
}

fn media_error(fetch: MediaFetch) -> AppError {
    match fetch {
        MediaFetch::Challenge { .. } => AppError::Blocked {
            barrier: Barrier::WafChallenge,
            note: "the CDN edge returned the JavaScript challenge; the client does not solve it",
        },
        MediaFetch::RateLimited { retry_after, .. } => AppError::RateLimited { retry_after },
        MediaFetch::NetworkError { message, .. } => AppError::Network { message },
        MediaFetch::Http { status, .. } => AppError::Transport { status },
        MediaFetch::Redirect { status, .. } => AppError::Transport { status },
        MediaFetch::Empty { .. } => AppError::Empty,
        MediaFetch::TooLarge {
            observed, limit, ..
        } => AppError::TooLarge { observed, limit },
        MediaFetch::Cancelled { .. } => AppError::Cancelled,
        MediaFetch::Interrupted { message, .. } => AppError::Network { message },
        MediaFetch::Ok { .. } => AppError::Media("unexpected media classification".to_owned()),
    }
}

/// Bounded CDN media loader: cache first, then a capped HTTP GET with `Range`
/// resume, container validation and an atomic cache write.
#[derive(Clone)]
pub struct MediaService {
    client: Option<AnonymousClient>,
    cache: Option<Arc<Mutex<MediaCache>>>,
    limits: MediaLimits,
    /// Shared decoded-poster cache so prefetched covers hit the memory cache.
    thumbnails: Option<Arc<ThumbnailService>>,
}

impl MediaService {
    pub fn new(client: AnonymousClient, cache: Option<Arc<Mutex<MediaCache>>>) -> Self {
        let thumbnails = Some(Arc::new(ThumbnailService::new(client.clone())));
        Self {
            client: Some(client),
            cache,
            limits: MediaLimits::DEFAULT,
            thumbnails,
        }
    }

    /// Cache read/write only. `--offline` uses this so a clip cached in an
    /// earlier session still plays without opening a socket.
    pub fn cache_only(cache: Option<Arc<Mutex<MediaCache>>>) -> Self {
        Self {
            client: None,
            cache,
            limits: MediaLimits::DEFAULT,
            thumbnails: None,
        }
    }

    /// True when this service may open a socket.
    pub fn online(&self) -> bool {
        self.client.is_some()
    }

    pub fn with_limits(mut self, limits: MediaLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn limits(&self) -> MediaLimits {
        self.limits
    }

    pub fn cache(&self) -> Option<Arc<Mutex<MediaCache>>> {
        self.cache.clone()
    }

    /// Cache hit without touching the network. A row whose file is missing,
    /// truncated or not a playable container is evicted and treated as a miss.
    pub fn cached(&self, item_id: &str, url: &str, now: u64) -> Option<MediaPayload> {
        let key = media_cache_key(item_id, url)?;
        let cache = self.cache.as_ref()?;
        let mut guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = guard.get(&key, now).ok().flatten()?;
        let bytes = std::fs::read(&entry.path).ok()?;
        if bytes.len() as u64 != entry.bytes || Movie::parse(&bytes).is_err() {
            let _ = guard.remove(&key);
            return None;
        }
        Some(MediaPayload {
            item_id: item_id.to_owned(),
            source: MediaSource::Cached,
            bytes,
            cache_path: Some(entry.path),
        })
    }

    /// Load one item's media. Cache first; otherwise stream with a byte cap,
    /// resume an interrupted stream with `Range`, validate the container, then
    /// write the file to the cache. Cancellation is cooperative and checked
    /// between chunks.
    pub async fn load(
        &self,
        item_id: &str,
        url: &str,
        now: u64,
        cancelled: &AtomicBool,
    ) -> Result<MediaPayload, AppError> {
        let parsed = Url::parse(url).map_err(|_| policy_error())?;
        let key = media_cache_key(item_id, url).ok_or_else(policy_error)?;
        if let Some(payload) = self.cached(item_id, url, now) {
            return Ok(payload);
        }
        let Some(client) = &self.client else {
            return Err(AppError::Network {
                message: "offline mode",
            });
        };

        let mut assembled: Vec<u8> = Vec::new();
        let mut attempts = 0u32;
        loop {
            if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(AppError::Cancelled);
            }
            attempts += 1;
            let resume_from = assembled.len() as u64;
            let fetch = client
                .get_media(parsed.clone(), resume_from, self.limits, cancelled)
                .await?;
            match fetch {
                MediaFetch::Ok {
                    bytes,
                    resumed,
                    total,
                    ..
                } => {
                    if resumed && !assembled.is_empty() {
                        assembled.extend_from_slice(&bytes);
                    } else {
                        assembled = bytes;
                    }
                    let complete = total.is_none_or(|total| assembled.len() as u64 >= total);
                    if complete || attempts >= MAX_MEDIA_ATTEMPTS || assembled.is_empty() {
                        break;
                    }
                }
                MediaFetch::Interrupted { bytes, resumed, .. } => {
                    if resumed && !assembled.is_empty() {
                        assembled.extend_from_slice(&bytes);
                    } else {
                        assembled = bytes;
                    }
                    if attempts >= MAX_MEDIA_ATTEMPTS {
                        return Err(AppError::Network {
                            message: "media stream interrupted",
                        });
                    }
                }
                MediaFetch::NetworkError { message, .. } => {
                    if attempts >= MAX_MEDIA_ATTEMPTS {
                        return Err(AppError::Network { message });
                    }
                }
                MediaFetch::Cancelled { .. } => return Err(AppError::Cancelled),
                other => return Err(media_error(other)),
            }
            // Transient transport failures and interrupted/resumed bodies are
            // retried after a short cooperative backoff, bounded by attempts.
            let delay_ms = u64::from(attempts.min(3)) * 20;
            stream::sleep_cancel(std::time::Duration::from_millis(delay_ms), cancelled).await;
        }

        if assembled.is_empty() {
            return Err(AppError::Empty);
        }
        if let Err(error) = Movie::parse(&assembled) {
            return Err(AppError::Media(error.to_string()));
        }

        let mut cache_path = None;
        if let Some(cache) = &self.cache {
            let host = parsed.host_str().unwrap_or_default().to_owned();
            let path = parsed.path().to_owned();
            let mut guard = cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match guard.put(
                MediaWrite {
                    key: &key,
                    item_id,
                    url_host: &host,
                    url_path: &path,
                    fetched_at: now,
                    last_used_at: now,
                },
                &assembled,
            ) {
                Ok(entry) => cache_path = Some(entry.path),
                // A clip larger than the whole budget, or an empty/invalid key,
                // is still playable from memory; it just is not cached.
                Err(StoreError::MediaTooLarge { .. })
                | Err(StoreError::EmptyMedia)
                | Err(StoreError::InvalidCacheKey) => {}
                Err(_) => {}
            }
        }

        Ok(MediaPayload {
            item_id: item_id.to_owned(),
            source: MediaSource::Streaming,
            bytes: assembled,
            cache_path,
        })
    }

    /// Fetch and decode one cover through the same identity-free client.
    /// Used by the bounded N+1 prefetch; errors are not interesting to it.
    pub async fn cover(&self, url: &str, fetched_at: u64) -> Option<DecodedPoster> {
        let thumbnails = self.thumbnails.as_ref()?;
        thumbnails.fetch_cover(url, fetched_at).await.ok()
    }

    pub fn cache_usage(&self) -> Option<MediaCacheUsage> {
        let cache = self.cache.as_ref()?;
        cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .usage()
            .ok()
    }

    /// Remove every media-cache row and file. Returns the row count.
    pub fn clear_cache(&self) -> Result<u64, AppError> {
        let Some(cache) = &self.cache else {
            return Ok(0);
        };
        cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear()
            .map_err(|error| AppError::Cache(error.to_string()))
    }
}

/// Profile header, stats and videos. The SSR header remains available
/// anonymously; the authenticated JSON detail and post list use the signed
/// endpoint with the persisted session.
pub struct ProfileService {
    client: AnonymousClient,
    map: Box<dyn CapabilityMap>,
}

impl ProfileService {
    pub fn new(client: AnonymousClient) -> Self {
        Self::with_map(client, Box::new(tiktok_core::DefaultCapabilityMap))
    }

    pub fn with_map(client: AnonymousClient, map: Box<dyn CapabilityMap>) -> Self {
        Self { client, map }
    }

    /// Public server-rendered profile header (`/@handle`).
    pub async fn load_header(&self, handle: &str) -> Result<ProfileHeader, AppError> {
        let url = profile_url(self.client.base(), handle).map_err(|_| policy_error())?;
        let fetch = self.client.get(url).await?;
        let body = page_body(fetch)?;
        Ok(parse_profile_html(&body)?)
    }
}

/// Signed-in social mutations: Like/Unlike, Follow/Unfollow, Favorite/Bookmark
/// and publishing a comment. Every call requires an authenticated session and
/// signs the request URL through the QuickJS web SDK.
pub struct SocialService {
    client: AnonymousClient,
    map: Box<dyn CapabilityMap>,
}

impl SocialService {
    pub fn new(client: AnonymousClient, map: Box<dyn CapabilityMap>) -> Self {
        Self { client, map }
    }

    pub async fn set_liked(&self, aweme_id: &str, liked: bool) -> Result<(), AppError> {
        ensure_available(self.map.as_ref(), Capability::Like)?;
        require_signed_in(&self.client)?;
        let url = like_url(self.client.base(), aweme_id, liked).map_err(|_| policy_error())?;
        let body = form_body(&[
            ("aweme_id", aweme_id),
            ("type", if liked { "1" } else { "0" }),
        ]);
        let fetch = self
            .client
            .signed_post_form(url, &body, "https://www.tiktok.com/")
            .await?;
        mutation_body(fetch).map(|_| ())
    }

    pub async fn set_followed(
        &self,
        user_id: &str,
        sec_uid: &str,
        follow: bool,
    ) -> Result<(), AppError> {
        ensure_available(self.map.as_ref(), Capability::Follow)?;
        require_signed_in(&self.client)?;
        let url =
            follow_url(self.client.base(), user_id, sec_uid, follow).map_err(|_| policy_error())?;
        let body = form_body(&[
            ("user_id", user_id),
            ("sec_user_id", sec_uid),
            ("type", if follow { "1" } else { "0" }),
            ("from", "0"),
            ("from_pre", "0"),
        ]);
        let fetch = self
            .client
            .signed_post_form(url, &body, "https://www.tiktok.com/")
            .await?;
        mutation_body(fetch).map(|_| ())
    }

    pub async fn set_bookmarked(&self, aweme_id: &str, bookmarked: bool) -> Result<(), AppError> {
        ensure_available(self.map.as_ref(), Capability::Like)?;
        require_signed_in(&self.client)?;
        let url =
            collect_url(self.client.base(), aweme_id, bookmarked).map_err(|_| policy_error())?;
        let body = form_body(&[
            ("aweme_id", aweme_id),
            ("action", if bookmarked { "1" } else { "0" }),
        ]);
        let fetch = self
            .client
            .signed_post_form(url, &body, "https://www.tiktok.com/")
            .await?;
        mutation_body(fetch).map(|_| ())
    }

    pub async fn publish_comment(
        &self,
        aweme_id: &str,
        text: &str,
    ) -> Result<Option<String>, AppError> {
        ensure_available(self.map.as_ref(), Capability::CommentPublish)?;
        require_signed_in(&self.client)?;
        let text = text.trim();
        if text.is_empty() || text.chars().count() > MAX_COMMENT_CHARS {
            return Err(AppError::Policy("comment text is invalid".to_owned()));
        }
        let url =
            comment_publish_url(self.client.base(), aweme_id, text).map_err(|_| policy_error())?;
        let body = form_body(&[("aweme_id", aweme_id), ("text", text), ("text_extra", "[]")]);
        let fetch = self
            .client
            .signed_post_form(url, &body, "https://www.tiktok.com/")
            .await?;
        let raw = mutation_body(fetch)?;
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
        let cid = value
            .get("comment")
            .and_then(|comment| comment.get("cid"))
            .or_else(|| value.get("cid"))
            .and_then(|cid| cid.as_str())
            .filter(|cid| !cid.is_empty())
            .map(str::to_owned);
        Ok(cid)
    }
}

fn form_body(pairs: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

/// One completed authenticated upload + publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadResult {
    pub project_id: String,
    pub video_id: String,
}

/// Web uploader: create project, request VOD upload auth, ApplyUploadInner,
/// upload 5 MiB chunks + commit through AWS SigV4 signed `/top/v1` requests,
/// then publish through the signed `/tiktok/web/project/post/v1/` route.
pub struct UploadService {
    client: AnonymousClient,
    map: Box<dyn CapabilityMap>,
}

impl UploadService {
    pub fn new(client: AnonymousClient, map: Box<dyn CapabilityMap>) -> Self {
        Self { client, map }
    }

    pub async fn upload(&self, path: &Path, caption: &str) -> Result<UploadResult, AppError> {
        ensure_available(self.map.as_ref(), Capability::SignedInSession)?;
        require_signed_in(&self.client)?;
        let caption = caption.trim();
        if caption.chars().count() > 2200 {
            return Err(AppError::Policy("caption is too long".to_owned()));
        }
        let metadata = std::fs::metadata(path)
            .map_err(|error| AppError::Io(format!("upload file: {error}")))?;
        if !metadata.is_file() {
            return Err(AppError::Policy("upload path is not a file".to_owned()));
        }
        let is_mp4 = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"));
        if !is_mp4 {
            return Err(AppError::Policy("upload requires an MP4 file".to_owned()));
        }
        let size = metadata.len();
        if size == 0 || size > MAX_UPLOAD_BYTES as u64 {
            return Err(AppError::Policy(
                "upload file size is out of range".to_owned(),
            ));
        }
        let bytes =
            std::fs::read(path).map_err(|error| AppError::Io(format!("upload read: {error}")))?;
        if bytes.len() as u64 != size {
            return Err(AppError::Io("upload file changed while reading".to_owned()));
        }

        let creation_id = pseudo_token(21);
        let project_id = self.create_project(&creation_id).await?;
        let auth = self.request_upload_auth().await?;
        let upload = self.apply_upload(&auth, size).await?;
        let upload_id = pseudo_uuid();
        self.transfer_chunks(&bytes, &upload, &upload_id).await?;
        self.commit_upload(&auth, &upload.session_key).await?;
        self.publish(&creation_id, &upload.video_id, caption)
            .await?;
        Ok(UploadResult {
            project_id,
            video_id: upload.video_id,
        })
    }

    async fn create_project(&self, creation_id: &str) -> Result<String, AppError> {
        let mut url = self
            .client
            .base()
            .join("/api/v1/web/project/create/")
            .map_err(|_| policy_error())?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("creation_id", creation_id)
                .append_pair("type", "1")
                .append_pair("aid", "1988");
        }
        let fetch = self
            .client
            .post_with_session(
                url,
                "",
                "application/x-www-form-urlencoded",
                "https://www.tiktok.com/upload",
            )
            .await?;
        let raw = mutation_body(fetch)?;
        let value: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
            AppError::Policy("upload project create returned invalid JSON".to_owned())
        })?;
        value
            .get("project")
            .and_then(|project| project.get("project_id"))
            .or_else(|| value.get("project_id"))
            .or_else(|| value.get("data").and_then(|data| data.get("project_id")))
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload project id is missing".to_owned()))
    }

    async fn request_upload_auth(&self) -> Result<UploadAuth, AppError> {
        let mut url = self
            .client
            .base()
            .join("/api/v1/video/upload/auth/")
            .map_err(|_| policy_error())?;
        url.query_pairs_mut().append_pair("aid", "1988");
        let fetch = self
            .client
            .get_with_session(url, "https://www.tiktok.com/upload")
            .await?;
        let raw = mutation_body(fetch)?;
        let value: serde_json::Value = serde_json::from_str(&raw)
            .map_err(|_| AppError::Policy("upload auth returned invalid JSON".to_owned()))?;
        let token = value
            .get("video_token_v5")
            .or_else(|| value.get("video_token"))
            .ok_or_else(|| AppError::Policy("upload auth token is missing".to_owned()))?;
        let access_key = token
            .get("access_key_id")
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload auth access key is missing".to_owned()))?;
        let secret_key = token
            .get("secret_acess_key")
            .or_else(|| token.get("secret_access_key"))
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload auth secret key is missing".to_owned()))?;
        let session_token = token
            .get("session_token")
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload auth session token is missing".to_owned()))?;
        let region = token
            .get("region")
            .and_then(json_text)
            .unwrap_or_else(|| "ap-singapore-1".to_owned());
        Ok(UploadAuth {
            access_key,
            secret_key,
            session_token,
            region,
        })
    }

    async fn apply_upload(
        &self,
        auth: &UploadAuth,
        file_size: u64,
    ) -> Result<UploadNode, AppError> {
        let mut url = self
            .client
            .base()
            .join("/top/v1")
            .map_err(|_| policy_error())?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("Action", "ApplyUploadInner")
                .append_pair("Version", "2020-11-19")
                .append_pair("SpaceName", "tiktok")
                .append_pair("FileType", "video")
                .append_pair("IsInner", "1")
                .append_pair("FileSize", &file_size.to_string())
                .append_pair("s", "g158iqx8434");
        }
        let signed = aws_sigv4_headers("GET", &url, auth, b"");
        let extra: Vec<(&str, &str)> = signed
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let fetch = self
            .client
            .get_with_session_extra(url, "https://www.tiktok.com/upload", &extra)
            .await?;
        let raw = upload_body(fetch)?;
        let value: serde_json::Value = serde_json::from_str(&raw)
            .map_err(|_| AppError::Policy("upload apply returned invalid JSON".to_owned()))?;
        let node = value
            .get("Result")
            .and_then(|result| result.get("InnerUploadAddress"))
            .and_then(|address| address.get("UploadNodes"))
            .and_then(|nodes| nodes.get(0))
            .ok_or_else(|| AppError::Policy("upload node is missing".to_owned()))?;
        let video_id = node
            .get("Vid")
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload video id is missing".to_owned()))?;
        let store_uri = node
            .get("StoreInfos")
            .and_then(|infos| infos.get(0))
            .and_then(|info| info.get("StoreUri"))
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload store uri is missing".to_owned()))?;
        let video_auth = node
            .get("StoreInfos")
            .and_then(|infos| infos.get(0))
            .and_then(|info| info.get("Auth"))
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload store auth is missing".to_owned()))?;
        let upload_host = node
            .get("UploadHost")
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload host is missing".to_owned()))?;
        let session_key = node
            .get("SessionKey")
            .and_then(json_text)
            .ok_or_else(|| AppError::Policy("upload session key is missing".to_owned()))?;
        Ok(UploadNode {
            video_id,
            store_uri,
            video_auth,
            upload_host,
            session_key,
        })
    }

    async fn transfer_chunks(
        &self,
        bytes: &[u8],
        upload: &UploadNode,
        upload_id: &str,
    ) -> Result<(), AppError> {
        let mut crcs = Vec::new();
        for (index, chunk) in bytes.chunks(UPLOAD_CHUNK_BYTES).enumerate() {
            let crc = crc32(chunk).to_string();
            crcs.push(crc.clone());
            let mut url = self.upload_url(
                upload,
                &format!(
                    "partNumber={}&uploadID={upload_id}&phase=transfer",
                    index + 1
                ),
            )?;
            let _ = &mut url;
            let headers = [
                ("Authorization", upload.video_auth.as_str()),
                ("Content-Type", "application/octet-stream"),
                ("Content-Disposition", "attachment; filename=\"undefined\""),
                ("Content-Crc32", crc.as_str()),
            ];
            let fetch = self.client.post_raw(url, chunk.to_vec(), &headers).await?;
            upload_body(fetch)?;
        }
        let finish_body = crcs
            .iter()
            .enumerate()
            .map(|(index, crc)| format!("{}:{crc}", index + 1))
            .collect::<Vec<_>>()
            .join(",");
        let url = self.upload_url(
            upload,
            &format!("uploadID={upload_id}&phase=finish&uploadmode=part"),
        )?;
        let headers = [
            ("Authorization", upload.video_auth.as_str()),
            ("Content-Type", "text/plain;charset=UTF-8"),
        ];
        let fetch = self
            .client
            .post_raw(url, finish_body.into_bytes(), &headers)
            .await?;
        upload_body(fetch)?;
        Ok(())
    }

    fn upload_url(&self, upload: &UploadNode, query: &str) -> Result<Url, AppError> {
        let base = if upload.upload_host.starts_with("http://")
            || upload.upload_host.starts_with("https://")
        {
            upload.upload_host.trim_end_matches('/').to_owned()
        } else {
            let scheme = if self.client.base().scheme() == "http" {
                "http"
            } else {
                "https"
            };
            format!(
                "{scheme}://{}/{}",
                upload.upload_host.trim_end_matches('/'),
                upload.store_uri.trim_start_matches('/')
            )
        };
        let url = if upload.upload_host.starts_with("http://")
            || upload.upload_host.starts_with("https://")
        {
            format!(
                "{base}/{}?{query}",
                upload.store_uri.trim_start_matches('/')
            )
        } else {
            format!("{base}?{query}")
        };
        Url::parse(&url).map_err(|_| policy_error())
    }

    async fn commit_upload(&self, auth: &UploadAuth, session_key: &str) -> Result<(), AppError> {
        let mut url = self
            .client
            .base()
            .join("/top/v1")
            .map_err(|_| policy_error())?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("Action", "CommitUploadInner")
                .append_pair("Version", "2020-11-19")
                .append_pair("SpaceName", "tiktok");
        }
        let body = serde_json::json!({
            "SessionKey": session_key,
            "Functions": [{"name": "GetMeta"}]
        })
        .to_string();
        let signed = aws_sigv4_headers("POST", &url, auth, body.as_bytes());
        let extra: Vec<(&str, &str)> = signed
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let fetch = self
            .client
            .post_with_session_extra(
                url,
                &body,
                "application/json",
                "https://www.tiktok.com/upload",
                &extra,
            )
            .await?;
        upload_body(fetch)?;
        Ok(())
    }

    async fn publish(
        &self,
        creation_id: &str,
        video_id: &str,
        caption: &str,
    ) -> Result<(), AppError> {
        let mut url = self
            .client
            .base()
            .join("/tiktok/web/project/post/v1/")
            .map_err(|_| policy_error())?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("app_name", "tiktok_web")
                .append_pair("channel", "tiktok_web")
                .append_pair("device_platform", "web")
                .append_pair("aid", "1988");
        }
        let body = serde_json::json!({
            "post_common_info": {
                "creation_id": creation_id,
                "enter_post_page_from": 1,
                "post_type": 3
            },
            "feature_common_info_list": [{
                "geofencing_regions": [],
                "playlist_name": "",
                "playlist_id": "",
                "tcm_params": "{\"commerce_toggle_info\":{}}",
                "sound_exemption": 0,
                "anchors": [],
                "vedit_common_info": {"draft": "", "video_id": video_id},
                "privacy_setting_info": {
                    "visibility_type": 0,
                    "allow_duet": 1,
                    "allow_stitch": 1,
                    "allow_comment": 1
                }
            }],
            "single_post_req_list": [{
                "batch_index": 0,
                "video_id": video_id,
                "is_long_video": 0,
                "single_post_feature_info": {
                    "text": caption,
                    "text_extra": [],
                    "markup_text": caption,
                    "music_info": {},
                    "poster_delay": 0
                }
            }]
        })
        .to_string();
        let fetch = self
            .client
            .signed_post_json(url, &body, "https://www.tiktok.com/upload")
            .await?;
        mutation_body(fetch).map(|_| ())
    }
}

const UPLOAD_CHUNK_BYTES: usize = 5 * 1024 * 1024;

struct UploadAuth {
    access_key: String,
    secret_key: String,
    session_token: String,
    region: String,
}

struct UploadNode {
    video_id: String,
    store_uri: String,
    video_auth: String,
    upload_host: String,
    session_key: String,
}

fn json_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn upload_body(fetch: Fetch) -> Result<String, AppError> {
    match fetch {
        Fetch::Empty { .. } => Ok(String::new()),
        other => {
            let body = page_body(other)?;
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body)
                && let Some(code) = value.get("status_code").and_then(|code| code.as_i64())
                && code != 0
            {
                return Err(AppError::Policy(format!(
                    "upload step rejected (status_code={code})"
                )));
            }
            Ok(body)
        }
    }
}

fn pseudo_bytes(mut seed: u64, len: usize) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let mut out = Vec::with_capacity(len);
    let mut counter = 0_u32;
    while out.len() < len {
        let mut hasher = Sha256::new();
        hasher.update(seed.to_le_bytes());
        hasher.update(now.to_le_bytes());
        hasher.update(std::process::id().to_le_bytes());
        hasher.update(counter.to_le_bytes());
        let digest = hasher.finalize();
        let take = (len - out.len()).min(digest.len());
        out.extend_from_slice(&digest[..take]);
        seed = seed.wrapping_add(1);
        counter = counter.wrapping_add(1);
    }
    out
}

fn pseudo_token(len: usize) -> String {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    pseudo_bytes(0x51a7, len)
        .into_iter()
        .map(|byte| ALPHABET[(byte as usize) % ALPHABET.len()] as char)
        .collect()
}

fn pseudo_uuid() -> String {
    let mut bytes = pseudo_bytes(0x9e37, 16);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0_u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        block[..32].copy_from_slice(&digest);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0x36_u8; 64];
    let mut outer_pad = [0x5c_u8; 64];
    for index in 0..64 {
        inner_pad[index] ^= block[index];
        outer_pad[index] ^= block[index];
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(data);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    let digest = outer.finalize();
    let mut out = [0_u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn aws_uri_encode(input: &str, encode_slash: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~')
            || (!encode_slash && byte == b'/')
        {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

fn aws_datetime(seconds: u64) -> (String, String) {
    let days = (seconds / 86_400) as i64;
    let seconds_of_day = seconds % 86_400;
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    // Howard Hinnant's civil-from-days conversion.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let date = format!("{year:04}{m:02}{d:02}");
    let timestamp = format!("{date}T{hour:02}{minute:02}{second:02}Z");
    (date, timestamp)
}

fn aws_host(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port)
            if !((url.scheme() == "https" && port == 443)
                || (url.scheme() == "http" && port == 80)) =>
        {
            format!("{host}:{port}")
        }
        _ => host.to_owned(),
    }
}

fn aws_sigv4_headers(
    method: &str,
    url: &Url,
    auth: &UploadAuth,
    payload: &[u8],
) -> Vec<(String, String)> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (date, timestamp) = aws_datetime(now);
    let host = aws_host(url);
    let payload_hash = hex_lower(&Sha256::digest(payload));
    let canonical_uri = aws_uri_encode(url.path(), false);
    let mut query_pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (aws_uri_encode(&key, true), aws_uri_encode(&value, true)))
        .collect();
    query_pairs.sort();
    let canonical_query = query_pairs
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let canonical_headers = format!(
        "host:{host}\nx-amz-date:{timestamp}\nx-amz-security-token:{}\n",
        auth.session_token
    );
    let signed_headers = "host;x-amz-date;x-amz-security-token";
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let scope = format!("{date}/{}/vod/aws4_request", auth.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{}",
        hex_lower(&Sha256::digest(canonical_request.as_bytes()))
    );
    let k_date = hmac_sha256(
        format!("AWS4{}", auth.secret_key).as_bytes(),
        date.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, auth.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"vod");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
        auth.access_key
    );
    vec![
        ("x-amz-date".to_owned(), timestamp),
        (
            "x-amz-security-token".to_owned(),
            auth.session_token.clone(),
        ),
        ("Authorization".to_owned(), authorization),
    ]
}

impl ProfileService {
    /// Authenticated JSON profile detail (`/api/user/detail/`). Falls back to
    /// the public SSR header if the JSON body is not usable.
    pub async fn load_detail(&self, handle: &str) -> Result<ProfileHeader, AppError> {
        ensure_available(self.map.as_ref(), Capability::ProfileMetadata)?;
        require_signed_in(&self.client)?;
        let url = profile_detail_url(self.client.base(), handle).map_err(|_| policy_error())?;
        let fetch = self
            .client
            .signed_get(url, "https://www.tiktok.com/")
            .await?;
        let body = page_body(fetch)?;
        parse_profile_json(&body)
            .or_else(|primary| parse_profile_html(&body).map_err(|_| AppError::Parse(primary)))
    }

    /// Authenticated profile video grid (`/api/post/item_list/`).
    pub async fn load_videos(
        &self,
        sec_uid: &str,
        cursor: Option<u64>,
        count: u32,
    ) -> Result<FeedPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::ProfileGrid)?;
        require_signed_in(&self.client)?;
        let url = post_list_url(self.client.base(), sec_uid, cursor, count)
            .map_err(|_| policy_error())?;
        let fetch = self
            .client
            .signed_get(url, "https://www.tiktok.com/")
            .await?;
        let body = page_body(fetch)?;
        Ok(parse_feed_json(&body)?)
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

/// Signed general search (`/api/search/general/full/`).
pub struct SearchService {
    client: AnonymousClient,
    map: Box<dyn CapabilityMap>,
}

impl SearchService {
    pub fn new(client: AnonymousClient, map: Box<dyn CapabilityMap>) -> Self {
        Self { client, map }
    }

    pub async fn load(
        &self,
        keyword: &str,
        cursor: Option<u64>,
        count: u32,
    ) -> Result<SearchPage, AppError> {
        ensure_available(self.map.as_ref(), Capability::SearchResults)?;
        require_signed_in(&self.client)?;
        let url =
            search_url(self.client.base(), keyword, cursor, count).map_err(|_| policy_error())?;
        let fetch = self
            .client
            .signed_get(url, "https://www.tiktok.com/search")
            .await?;
        let body = match fetch {
            Fetch::Empty { .. } => {
                return Err(AppError::Blocked {
                    barrier: Barrier::Attestation,
                    note: "signed search returned an empty body; TikTok requires an attested signed-in session",
                });
            }
            other => page_body(other)?,
        };
        let page = parse_search(&body)?;
        if page.status_code != 0 {
            return Err(AppError::Policy(format!(
                "search rejected (status_code={})",
                page.status_code
            )));
        }
        Ok(page)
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

/// Local-only saved/liked library and watch history. The data lives in the
/// SQLite `library_items` table and never syncs to a server: it works without a
/// session and survives restarts on the same device.
#[derive(Clone)]
pub struct LibraryService {
    store: Arc<Mutex<Store>>,
}

impl LibraryService {
    pub fn new(store: Store) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
        }
    }

    fn with_store<T>(
        &self,
        action: impl FnOnce(&mut Store) -> Result<T, StoreError>,
    ) -> Result<T, AppError> {
        let mut store = self
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        action(&mut store).map_err(|error| AppError::Io(error.to_string()))
    }

    /// Refresh the metadata snapshot and count one watch-history view.
    pub fn record_view(&self, item: &LibraryItemRecord, now: u64) -> Result<(), AppError> {
        self.with_store(|store| {
            store.upsert_library_snapshot(item)?;
            store.increment_library_view(&item.id, now)?;
            Ok(())
        })
    }

    /// Refresh the metadata snapshot and mark the media bytes locally cached.
    pub fn mark_cached(&self, item: &LibraryItemRecord, now: u64) -> Result<(), AppError> {
        self.with_store(|store| {
            store.upsert_library_snapshot(item)?;
            store.mark_library_cached(&item.id, now)?;
            Ok(())
        })
    }

    /// Set the local like flag, refreshing the snapshot first when needed.
    pub fn set_liked(
        &self,
        item: &LibraryItemRecord,
        liked: bool,
        now: u64,
    ) -> Result<(), AppError> {
        self.with_store(|store| {
            store.upsert_library_snapshot(item)?;
            store.set_library_liked(&item.id, liked, now)?;
            Ok(())
        })
    }

    /// Set the local bookmark flag, refreshing the snapshot first when needed.
    pub fn set_bookmarked(
        &self,
        item: &LibraryItemRecord,
        bookmarked: bool,
        now: u64,
    ) -> Result<(), AppError> {
        self.with_store(|store| {
            store.upsert_library_snapshot(item)?;
            store.set_library_bookmarked(&item.id, bookmarked, now)?;
            Ok(())
        })
    }

    /// Set a flag on an already stored row; returns false when absent.
    pub fn set_liked_by_id(&self, id: &str, liked: bool, now: u64) -> Result<bool, AppError> {
        self.with_store(|store| store.set_library_liked(id, liked, now))
    }

    /// Set a bookmark on an already stored row; returns false when absent.
    pub fn set_bookmarked_by_id(
        &self,
        id: &str,
        bookmarked: bool,
        now: u64,
    ) -> Result<bool, AppError> {
        self.with_store(|store| store.set_library_bookmarked(id, bookmarked, now))
    }

    pub fn saved(&self) -> Result<Vec<LibraryItemRecord>, AppError> {
        self.with_store(|store| store.saved_library_items())
    }

    pub fn liked(&self) -> Result<Vec<LibraryItemRecord>, AppError> {
        self.with_store(|store| store.liked_library_items())
    }

    pub fn history(&self) -> Result<Vec<LibraryItemRecord>, AppError> {
        self.with_store(|store| store.history_library_items())
    }

    pub fn all(&self) -> Result<Vec<LibraryItemRecord>, AppError> {
        self.with_store(|store| store.all_library_items())
    }

    pub fn search(&self, query: &str) -> Result<Vec<LibraryItemRecord>, AppError> {
        self.with_store(|store| store.search_library(query))
    }

    pub fn clear_history(&self) -> Result<u64, AppError> {
        self.with_store(|store| store.clear_library_history())
    }

    pub fn count(&self) -> Result<u64, AppError> {
        self.with_store(|store| store.count_library_items())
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
    fn poster_memory_is_bounded_and_lru() {
        let mut memory = PosterMemory::default();
        let poster = || DecodedPoster {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
        };
        for index in 0..POSTER_MEMORY_ENTRIES + 4 {
            memory.insert(format!("k{index}"), poster());
        }
        assert_eq!(memory.len(), POSTER_MEMORY_ENTRIES);
        assert_eq!(memory.bytes(), POSTER_MEMORY_ENTRIES * 4);
        assert!(!memory.entries.contains_key("k0"));
        assert!(memory.get("k4").is_some());
        memory.insert("fresh".to_owned(), poster());
        assert_eq!(memory.len(), POSTER_MEMORY_ENTRIES);
        assert!(memory.entries.contains_key("k4"));
        assert!(!memory.entries.contains_key("k5"));

        memory.insert("oversize".to_owned(), poster());
        let oversized = DecodedPoster {
            width: 1,
            height: 1,
            rgba: vec![0; POSTER_MEMORY_BYTES + 4],
        };
        memory.insert("too-big".to_owned(), oversized);
        assert!(!memory.entries.contains_key("too-big"));
        assert_eq!(memory.len(), POSTER_MEMORY_ENTRIES);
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

    fn media_fixture() -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/media/testh264_3s.mp4"),
        )
        .expect("mp4 fixture")
    }

    fn media_temp_root(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "tiktok-app-media-{name}-{}-{unique}",
            std::process::id()
        ))
    }

    fn media_cache(root: &Path, budget: u64) -> Arc<Mutex<MediaCache>> {
        Arc::new(Mutex::new(
            MediaCache::open_in_memory(root, budget).expect("media cache"),
        ))
    }

    #[test]
    fn media_cache_key_ignores_expiring_query_and_separates_items() {
        let first = "https://v19.tiktokcdn.com/video/tos/clip.mp4?expire=1&sig=abc";
        let refreshed = "https://v19.tiktokcdn.com/video/tos/clip.mp4?expire=2&sig=def";
        let a = media_cache_key("7697248772358769938", first).expect("key");
        let b = media_cache_key("7697248772358769938", refreshed).expect("key");
        assert_eq!(a, b, "the expiring query must not change the key");
        assert_eq!(a.len(), 64);

        let other_item = media_cache_key("7697248772358769939", first).expect("key");
        assert_ne!(a, other_item);
        let other_host = media_cache_key(
            "7697248772358769938",
            "https://v16m.tiktokv.com/video/tos/clip.mp4",
        )
        .expect("key");
        assert_ne!(a, other_host);

        assert_eq!(media_cache_key("", first), None);
        assert_eq!(media_cache_key("id", "not a url"), None);
        assert_eq!(media_cache_key("id", "file:///tmp/clip.mp4"), None);
    }

    #[tokio::test]
    async fn cached_media_is_served_without_a_socket() {
        let root = media_temp_root("cached");
        let cache = media_cache(&root, 16 * 1024 * 1024);
        let bytes = media_fixture();
        let url = "https://v19.tiktokcdn.com/video/tos/clip.mp4?expire=1";
        let key = media_cache_key("item-1", url).expect("key");
        cache
            .lock()
            .expect("cache")
            .put(
                MediaWrite {
                    key: &key,
                    item_id: "item-1",
                    url_host: "v19.tiktokcdn.com",
                    url_path: "/video/tos/clip.mp4",
                    fetched_at: 1,
                    last_used_at: 1,
                },
                &bytes,
            )
            .expect("put");

        // Port 9 is closed: any network attempt would fail.
        let client = AnonymousClient::for_tests("http://127.0.0.1:9".parse().expect("base"), None)
            .expect("client");
        let service = MediaService::new(client, Some(Arc::clone(&cache)));

        let cached = service.cached("item-1", url, 2).expect("cache hit");
        assert_eq!(cached.source, MediaSource::Cached);
        assert_eq!(cached.bytes, bytes);

        let cancelled = AtomicBool::new(false);
        let loaded = service
            .load("item-1", url, 3, &cancelled)
            .await
            .expect("load");
        assert_eq!(loaded.source, MediaSource::Cached);
        assert_eq!(loaded.bytes.len(), bytes.len());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn cache_only_service_replays_a_hit_and_never_streams_a_miss() {
        let root = media_temp_root("cache-only");
        let cache = media_cache(&root, 16 * 1024 * 1024);
        let bytes = media_fixture();
        let url = "https://v19.tiktokcdn.com/video/tos/offline.mp4";
        let key = media_cache_key("item-offline", url).expect("key");
        cache
            .lock()
            .expect("cache")
            .put(
                MediaWrite {
                    key: &key,
                    item_id: "item-offline",
                    url_host: "v19.tiktokcdn.com",
                    url_path: "/video/tos/offline.mp4",
                    fetched_at: 1,
                    last_used_at: 1,
                },
                &bytes,
            )
            .expect("put");

        let service = MediaService::cache_only(Some(Arc::clone(&cache)));
        assert!(!service.online());
        let payload = service
            .load("item-offline", url, 2, &AtomicBool::new(false))
            .await
            .expect("cached");
        assert_eq!(payload.source, MediaSource::Cached);
        assert_eq!(payload.bytes.len(), bytes.len());

        let missing = service
            .load(
                "other",
                "https://v19.tiktokcdn.com/video/tos/missing.mp4",
                2,
                &AtomicBool::new(false),
            )
            .await;
        assert!(
            matches!(missing, Err(AppError::Network { .. })),
            "{missing:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn streaming_media_is_validated_cached_and_reused() {
        let server = wiremock::MockServer::start().await;
        let bytes = media_fixture();
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/video.mp4"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "video/mp4")
                    .set_body_bytes(bytes.clone()),
            )
            .mount(&server)
            .await;

        let root = media_temp_root("stream");
        let cache = media_cache(&root, 16 * 1024 * 1024);
        let client =
            AnonymousClient::for_tests(server.uri().parse().expect("base"), None).expect("client");
        let service = MediaService::new(client, Some(Arc::clone(&cache)));
        let url = format!("{}/video.mp4?expire=1", server.uri());

        let cancelled = AtomicBool::new(false);
        let loaded = service
            .load("item-1", &url, 10, &cancelled)
            .await
            .expect("stream");
        assert_eq!(loaded.source, MediaSource::Streaming);
        assert_eq!(loaded.bytes.len(), bytes.len());
        let path = loaded.cache_path.expect("cached path");
        assert!(path.is_file());
        assert_eq!(std::fs::read(&path).expect("read"), bytes);

        let usage = service.cache_usage().expect("usage");
        assert_eq!(usage.entries, 1);
        assert_eq!(usage.bytes, bytes.len() as u64);

        // A refreshed URL with a different expiry is the same cache key.
        let refreshed = format!("{}/video.mp4?expire=2", server.uri());
        let again = service
            .load("item-1", &refreshed, 11, &cancelled)
            .await
            .expect("cached");
        assert_eq!(again.source, MediaSource::Cached);
        assert_eq!(
            server.received_requests().await.expect("requests").len(),
            1,
            "the second load must not touch the network"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn expired_url_403_falls_back_without_caching() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/expired.mp4"))
            .respond_with(wiremock::ResponseTemplate::new(403).set_body_string("expired"))
            .mount(&server)
            .await;

        let root = media_temp_root("403");
        let cache = media_cache(&root, 16 * 1024 * 1024);
        let client =
            AnonymousClient::for_tests(server.uri().parse().expect("base"), None).expect("client");
        let service = MediaService::new(client, Some(Arc::clone(&cache)));
        let outcome = service
            .load(
                "item-1",
                &format!("{}/expired.mp4", server.uri()),
                1,
                &AtomicBool::new(false),
            )
            .await;
        assert!(
            matches!(outcome, Err(AppError::Transport { status: 403 })),
            "{outcome:?}"
        );
        assert_eq!(service.cache_usage().expect("usage").entries, 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn invalid_container_is_rejected_and_not_cached() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/broken.mp4"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_bytes(b"not an mp4".to_vec()),
            )
            .mount(&server)
            .await;

        let root = media_temp_root("invalid");
        let cache = media_cache(&root, 16 * 1024 * 1024);
        let client =
            AnonymousClient::for_tests(server.uri().parse().expect("base"), None).expect("client");
        let service = MediaService::new(client, Some(Arc::clone(&cache)));
        let outcome = service
            .load(
                "item-1",
                &format!("{}/broken.mp4", server.uri()),
                1,
                &AtomicBool::new(false),
            )
            .await;
        assert!(matches!(outcome, Err(AppError::Media(_))), "{outcome:?}");
        assert_eq!(service.cache_usage().expect("usage").entries, 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn cancelled_media_request_is_its_own_error() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/video.mp4"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(media_fixture()))
            .mount(&server)
            .await;

        let root = media_temp_root("cancel");
        let cache = media_cache(&root, 16 * 1024 * 1024);
        let client =
            AnonymousClient::for_tests(server.uri().parse().expect("base"), None).expect("client");
        let service = MediaService::new(client, Some(Arc::clone(&cache)));
        let cancelled = AtomicBool::new(true);
        let outcome = service
            .load(
                "item-1",
                &format!("{}/video.mp4", server.uri()),
                1,
                &cancelled,
            )
            .await;
        assert!(matches!(outcome, Err(AppError::Cancelled)), "{outcome:?}");
        assert_eq!(service.cache_usage().expect("usage").entries, 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn oversized_media_is_capped_before_validation() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/big.mp4"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(vec![b'A'; 100]))
            .mount(&server)
            .await;

        let root = media_temp_root("cap");
        let cache = media_cache(&root, 16 * 1024 * 1024);
        let client =
            AnonymousClient::for_tests(server.uri().parse().expect("base"), None).expect("client");
        let service = MediaService::new(client, Some(Arc::clone(&cache)))
            .with_limits(MediaLimits::with_max_bytes(16));
        let outcome = service
            .load(
                "item-1",
                &format!("{}/big.mp4", server.uri()),
                1,
                &AtomicBool::new(false),
            )
            .await;
        assert!(
            matches!(
                outcome,
                Err(AppError::TooLarge {
                    limit: 16,
                    observed: 100
                })
            ),
            "{outcome:?}"
        );
        assert_eq!(service.cache_usage().expect("usage").entries, 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    fn library_record(id: &str, caption: &str) -> LibraryItemRecord {
        LibraryItemRecord {
            id: id.to_owned(),
            author_handle: "alice".to_owned(),
            author_name: "Alice".to_owned(),
            caption: caption.to_owned(),
            hashtags: vec!["Pet".to_owned()],
            music: Some("original sound".to_owned()),
            likes: 10,
            comments: 2,
            shares: 1,
            plays: 30,
            duration_s: 6,
            width: 576,
            height: 1024,
            published: Some("12/08/2026".to_owned()),
            liked: false,
            bookmarked: false,
            saved_at: None,
            last_viewed_at: None,
            cached_at: None,
            view_count: 0,
        }
    }

    #[test]
    fn library_service_records_local_history_flags_and_search() {
        let store = open_memory_store().expect("store");
        let library = LibraryService::new(store);
        assert_eq!(library.count().expect("count"), 0);
        assert!(!library.set_liked_by_id("missing", true, 1).expect("none"));

        let cat = library_record("1", "Mèo con dễ thương");
        let dog = library_record("2", "Chú chó ngoài vườn");
        library.record_view(&cat, 100).expect("view cat");
        library.record_view(&dog, 110).expect("view dog");
        library.record_view(&cat, 120).expect("view cat again");
        library.set_liked(&cat, true, 130).expect("like cat");
        library.set_bookmarked(&dog, true, 140).expect("save dog");
        library.mark_cached(&dog, 150).expect("cache dog");

        let history = library.history().expect("history");
        assert_eq!(
            history
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            vec!["1", "2"]
        );
        let stored_cat = history.iter().find(|item| item.id == "1").expect("cat");
        assert_eq!(stored_cat.view_count, 2);
        assert_eq!(stored_cat.last_viewed_at, Some(120));
        assert!(stored_cat.liked);

        let saved = library.saved().expect("saved");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, "2");
        assert!(saved[0].bookmarked);
        assert_eq!(saved[0].cached_at, Some(150));

        let liked = library.liked().expect("liked");
        assert_eq!(liked.len(), 1);
        assert_eq!(liked[0].id, "1");
        assert_eq!(liked[0].saved_at, Some(130));

        let found = library.search("meo").expect("search");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "1");
        assert_eq!(library.search("khong co").expect("search").len(), 0);

        assert_eq!(library.clear_history().expect("clear"), 2);
        assert!(library.history().expect("history").is_empty());
        assert_eq!(library.saved().expect("saved").len(), 1);
        assert_eq!(library.liked().expect("liked").len(), 1);
        assert_eq!(library.count().expect("count"), 2);

        library.set_liked(&cat, false, 200).expect("unlike cat");
        assert!(library.liked().expect("liked").is_empty());
        assert_eq!(library.count().expect("count"), 1);
    }
}

//! Transport for `tiktok.com`, WAF classification, and the host allow-list.
//!
//! This crate is the only place that opens a socket to TikTok. For the
//! anonymous For You pagination route it runs TikTok's own public page SDK in
//! embedded QuickJS (see [`signing`]) to produce the request attestation the
//! public web client sends. It has no CAPTCHA solving and no retry-on-challenge
//! behaviour. The only session state it keeps is the anonymous identity cookie
//! the edge itself issues plus the in-memory signing session, and those are
//! attached only to `tiktok.com` pages, never to CDN URLs.
//!
//! The classifier is the single most important function here. TikTok returns
//! the Slardar challenge with **HTTP 200**, so `status == 200` is not evidence
//! of a page. Callers must use [`classify`] (or [`WebClient::get`]) and handle
//! [`Fetch::Challenge`] as a terminal, documented state.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

mod signing;

pub use signing::{FeedBootstrap, parse_feed_bootstrap};

pub use reqwest::Url;
use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, COOKIE, HeaderMap,
    LOCATION, RANGE, RETRY_AFTER, SET_COOKIE,
};

/// Upper bound on a response we are willing to buffer. The largest observed SSR
/// page is ~460 KB; 8 MiB leaves room for growth without allowing a memory bomb.
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Upper bound on one cached media asset (a cover thumbnail is tens of KB).
pub const MAX_ASSET_BYTES: usize = 4 * 1024 * 1024;

/// Default ceiling for one media fetch. TikTok clips are single-digit MiB; the
/// cap is deliberately generous but finite so a hostile CDN cannot exhaust RAM.
pub const MAX_MEDIA_BYTES: usize = 64 * 1024 * 1024;

/// Tunable limits for a bounded media GET.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaLimits {
    /// Maximum bytes accepted from one response.
    pub max_bytes: usize,
}

impl MediaLimits {
    pub const DEFAULT: Self = Self {
        max_bytes: MAX_MEDIA_BYTES,
    };

    pub const fn with_max_bytes(max_bytes: usize) -> Self {
        Self { max_bytes }
    }
}

impl Default for MediaLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Exact size of the challenge stub captured on 2026-12-14 (E01).
pub const WAF_STUB_BYTES: usize = 1_462;

/// Marker that is present in the challenge stub and absent from real pages.
pub const WAF_MARKER: &str = "SlardarWAF";

/// The anonymous identity cookie TikTok's edge sets on a first page visit.
///
/// This constant is only a header name. No value is hard-coded, generated, or
/// logged; the client echoes back exactly what the edge issued.
pub const IDENTITY_COOKIE: &str = "ttwid";

/// The public web origin. All route builders take a base so tests can point
/// them at a loopback `wiremock` server without changing production code.
pub const WEB_ORIGIN: &str = "https://www.tiktok.com";

pub(crate) const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// The classified outcome of one GET. There is no "success" boolean: a
/// challenge, a rate limit, an empty body and a 500 are different states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetch {
    /// A full page (or a JSON body) that passed the challenge check.
    Ok { url: Url, status: u16, body: String },
    /// The edge returned the JavaScript challenge. This is terminal for the
    /// caller; the client does not retry, solve, or forge anything.
    Challenge { url: Url, bytes: usize },
    /// HTTP 429. The caller surfaces the limit; it never retries automatically.
    RateLimited {
        url: Url,
        status: u16,
        retry_after: Option<u64>,
    },
    /// HTTP 2xx with a blank body. Observed on some gated routes.
    Empty { url: Url, status: u16 },
    /// A non-2xx response that is not a redirect, rate limit, or challenge stub.
    Http { url: Url, status: u16 },
    /// A 3xx. Redirects are never followed by the classifier; the caller decides.
    Redirect {
        url: Url,
        status: u16,
        location: Option<String>,
    },
    /// The body exceeded [`MAX_BODY_BYTES`] and was discarded.
    TooLarge {
        url: Url,
        limit: usize,
        observed: usize,
    },
    /// The connection failed or the body stream broke. The message is a fixed
    /// category, never a URL with query or signature material.
    NetworkError { url: Url, message: &'static str },
}

impl Fetch {
    pub fn url(&self) -> &Url {
        match self {
            Fetch::Ok { url, .. }
            | Fetch::Challenge { url, .. }
            | Fetch::RateLimited { url, .. }
            | Fetch::Empty { url, .. }
            | Fetch::Http { url, .. }
            | Fetch::Redirect { url, .. }
            | Fetch::TooLarge { url, .. }
            | Fetch::NetworkError { url, .. } => url,
        }
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Fetch::Ok { status, .. }
            | Fetch::RateLimited { status, .. }
            | Fetch::Empty { status, .. }
            | Fetch::Http { status, .. }
            | Fetch::Redirect { status, .. } => Some(*status),
            Fetch::Challenge { .. } | Fetch::TooLarge { .. } | Fetch::NetworkError { .. } => None,
        }
    }
}

/// True only for the exact captured challenge shape.
///
/// The size check is intentional: a real page that happens to mention
/// `SlardarWAF` in a script must not be rejected. The rule is blunt and cheap to
/// update when the edge changes; it is asserted by a fixture test.
pub fn is_waf_challenge(body: &[u8]) -> bool {
    body.len() == WAF_STUB_BYTES && contains_bytes(body, WAF_MARKER.as_bytes())
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn retry_after(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
}

/// Classify a response. The order is deliberate:
///
/// 1. oversized bodies are discarded before any string work;
/// 2. the challenge check runs on **any** status, because HTTP 200 lies;
/// 3. redirects are surfaced rather than followed;
/// 4. HTTP 429 becomes [`Fetch::RateLimited`] with its `Retry-After` hint;
/// 5. other non-2xx becomes [`Fetch::Http`];
/// 6. a blank 2xx becomes [`Fetch::Empty`];
/// 7. everything else is a page.
pub fn classify(url: &Url, status: u16, headers: &HeaderMap, body: &[u8]) -> Fetch {
    if body.len() > MAX_BODY_BYTES {
        return Fetch::TooLarge {
            url: url.clone(),
            limit: MAX_BODY_BYTES,
            observed: body.len(),
        };
    }

    if is_waf_challenge(body) {
        return Fetch::Challenge {
            url: url.clone(),
            bytes: body.len(),
        };
    }

    if (300..400).contains(&status) {
        let location = headers
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        return Fetch::Redirect {
            url: url.clone(),
            status,
            location,
        };
    }

    if status == 429 {
        return Fetch::RateLimited {
            url: url.clone(),
            status,
            retry_after: retry_after(headers),
        };
    }

    if !(200..300).contains(&status) {
        return Fetch::Http {
            url: url.clone(),
            status,
        };
    }

    if body.iter().all(u8::is_ascii_whitespace) {
        return Fetch::Empty {
            url: url.clone(),
            status,
        };
    }

    Fetch::Ok {
        url: url.clone(),
        status,
        body: String::from_utf8_lossy(body).into_owned(),
    }
}

/// Parse the anonymous identity value out of `Set-Cookie` headers.
///
/// Manual parsing keeps the client clear of any cookie jar API: only the one
/// observed header name is accepted, the value ends at the first `;`, and
/// anything outside visible ASCII or longer than 4096 bytes is ignored.
pub fn capture_identity(headers: &HeaderMap) -> Option<String> {
    for value in headers.get_all(SET_COOKIE) {
        let Ok(text) = value.to_str() else {
            continue;
        };
        let Some(first) = text.split(';').next() else {
            continue;
        };
        let Some((name, value)) = first.trim().split_once('=') else {
            continue;
        };
        let value = value.trim();
        if name.trim() == IDENTITY_COOKIE
            && !value.is_empty()
            && value.len() <= 4096
            && value.bytes().all(|b| b.is_ascii_graphic())
        {
            return Some(value.to_owned());
        }
    }
    None
}

/// Which hosts this crate is willing to contact.
///
/// The strict policy is the shipped one. Loopback is a test-only opt-in so the
/// `wiremock` suite never needs a TikTok host and never touches the real edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostPolicy {
    pub allow_loopback: bool,
}

impl HostPolicy {
    pub const STRICT: Self = Self {
        allow_loopback: false,
    };

    pub const fn permitting_loopback() -> Self {
        Self {
            allow_loopback: true,
        }
    }

    pub fn check(&self, url: &Url) -> Result<(), WebError> {
        if url.scheme() != "https" && !(self.allow_loopback && url.scheme() == "http") {
            return Err(WebError::SchemeNotAllowed(url.scheme().to_owned()));
        }

        let host = url
            .host_str()
            .ok_or_else(|| WebError::HostNotAllowed(url.to_string()))?;
        if is_tiktok_host(host) || is_media_host(host) || self.is_loopback(host) {
            Ok(())
        } else {
            Err(WebError::HostNotAllowed(host.to_owned()))
        }
    }

    fn is_loopback(&self, host: &str) -> bool {
        self.allow_loopback && matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
    }
}

fn is_tiktok_host(host: &str) -> bool {
    host == "tiktok.com" || host.ends_with(".tiktok.com")
}

/// CDN suffixes observed in the saved fixtures. Cover thumbnails, avatars and
/// video segments live on these hosts; they never receive the identity cookie.
fn is_media_host(host: &str) -> bool {
    const SUFFIXES: [&str; 6] = [
        "tiktokcdn.com",
        "tiktokcdn-us.com",
        "tiktokcdn-eu.com",
        "tiktokcdn-in.com",
        "ttwstatic.com",
        "tiktokv.com",
    ];
    SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

/// Transport and policy errors. A challenge is **not** an error: it is a
/// [`Fetch`] outcome, so callers must make an explicit decision about it.
#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("host not allowed: {0}")]
    HostNotAllowed(String),
    #[error("scheme not allowed: {0}")]
    SchemeNotAllowed(String),
    #[error("invalid route input")]
    InvalidRoute,
    #[error("request attestation failed: {0}")]
    Signing(&'static str),
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
}

pub(crate) fn network_message(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "request timed out"
    } else if error.is_connect() {
        "connection failed"
    } else if error.is_body() || error.is_decode() {
        "body stream failed"
    } else {
        "request failed"
    }
}

/// A request policy plus a `reqwest` client.
///
/// The client has redirects disabled on purpose: a 3xx is information, and
/// following one could leave the allow-list without an explicit check.
#[derive(Clone)]
pub struct WebClient {
    client: reqwest::Client,
    policy: HostPolicy,
    identity: Arc<RwLock<Option<String>>>,
    /// Full authenticated cookie header captured from the isolated WebView
    /// login. Attached only to `tiktok.com` hosts, never to CDN or third-party
    /// hosts.
    auth_cookie: Arc<RwLock<Option<String>>>,
    feed_session: Arc<std::sync::Mutex<Option<signing::FeedSession>>>,
}

impl WebClient {
    /// The shipped client: TikTok hosts and CDNs only, HTTPS only.
    pub fn new() -> Result<Self, WebError> {
        Self::with_policy(HostPolicy::STRICT)
    }

    /// Test-only: also permits `http://127.0.0.1` and `http://localhost`.
    pub fn for_tests() -> Result<Self, WebError> {
        Self::with_policy(HostPolicy::permitting_loopback())
    }

    pub fn with_policy(policy: HostPolicy) -> Result<Self, WebError> {
        Self::with_identity(policy, None)
    }

    /// Build a client pre-loaded with a previously saved anonymous identity.
    pub fn with_identity(policy: HostPolicy, identity: Option<String>) -> Result<Self, WebError> {
        let client = reqwest::Client::builder()
            .user_agent(DEFAULT_USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            client,
            policy,
            identity: Arc::new(RwLock::new(identity)),
            auth_cookie: Arc::new(RwLock::new(None)),
            feed_session: Arc::new(std::sync::Mutex::new(None)),
        })
    }

    pub fn policy(&self) -> HostPolicy {
        self.policy
    }

    /// The current anonymous identity value, if the edge has issued one.
    pub fn identity(&self) -> Option<String> {
        self.identity.read().ok().and_then(|slot| slot.clone())
    }

    /// Install (or clear) the authenticated cookie header captured by the
    /// isolated WebView login. Any cached signing session is dropped so the
    /// next signed request picks up the new cookie set.
    pub fn set_auth_cookie(&self, cookie_header: Option<String>) -> Result<(), WebError> {
        let validated = match cookie_header {
            Some(value) if !value.trim().is_empty() => {
                let value = value.trim().to_owned();
                if !signing::valid_cookie_header(&value) {
                    return Err(WebError::Signing("session cookie header is invalid"));
                }
                Some(value)
            }
            _ => None,
        };
        if let Ok(mut slot) = self.auth_cookie.write() {
            *slot = validated;
        }
        if let Ok(mut slot) = self.feed_session.lock() {
            *slot = None;
        }
        Ok(())
    }

    /// The full authenticated cookie header, if a session is installed.
    pub fn auth_cookie(&self) -> Option<String> {
        self.auth_cookie.read().ok().and_then(|slot| slot.clone())
    }

    /// True when the installed cookie header carries a TikTok login session.
    pub fn has_auth_session(&self) -> bool {
        let Some(cookie) = self.auth_cookie() else {
            return false;
        };
        ["sessionid", "sid_tt", "uid_tt"].iter().any(|name| {
            signing::cookie_header_value(&cookie, name).is_some_and(|value| !value.is_empty())
        })
    }

    /// The CSRF token sent alongside authenticated mutations.
    pub fn csrf_token(&self) -> Option<String> {
        let cookie = self.auth_cookie()?;
        signing::cookie_header_value(&cookie, "tt_csrf_token").filter(|value| !value.is_empty())
    }

    fn absorb_identity(&self, headers: &HeaderMap) -> Option<String> {
        let value = capture_identity(headers)?;
        if let Ok(mut slot) = self.identity.write() {
            *slot = Some(value.clone());
        }
        Some(value)
    }

    /// The cookie header for a `tiktok.com` request: the full authenticated
    /// cookie set wins; otherwise the anonymous `ttwid` identity is sent.
    fn tiktok_cookie_header(&self) -> Option<String> {
        if let Some(auth) = self.auth_cookie() {
            if let Some(ttwid) = self.identity()
                && signing::cookie_header_value(&auth, IDENTITY_COOKIE).is_none()
            {
                let joined = format!("{auth}; {IDENTITY_COOKIE}={ttwid}");
                if signing::valid_cookie_header(&joined) {
                    return Some(joined);
                }
            }
            return Some(auth);
        }
        self.identity()
            .map(|value| format!("{IDENTITY_COOKIE}={value}"))
    }

    fn attach_identity(
        &self,
        request: reqwest::RequestBuilder,
        url: &Url,
    ) -> reqwest::RequestBuilder {
        let host = url.host_str().unwrap_or_default();
        if is_tiktok_host(host) {
            if let Some(cookie) = self.tiktok_cookie_header()
                && let Ok(value) = reqwest::header::HeaderValue::from_str(&cookie)
            {
                return request.header(COOKIE, value);
            }
            return request;
        }
        let may_send_identity = self.policy.allow_loopback && self.policy.is_loopback(host);
        if !may_send_identity {
            return request;
        }
        let Some(value) = self.identity() else {
            return request;
        };
        request.header(COOKIE, format!("{}={value}", IDENTITY_COOKIE))
    }

    /// GET a URL and classify the body. The body is streamed and abandoned once
    /// it would exceed [`MAX_BODY_BYTES`].
    pub async fn get(&self, url: Url) -> Result<Fetch, WebError> {
        let (fetch, _) = self.get_with_headers(url).await?;
        Ok(fetch)
    }

    /// GET variant that also returns the response headers so the signer can
    /// read the public cookies TikTok issues on its own `/foryou` page.
    pub(crate) async fn get_with_headers(&self, url: Url) -> Result<(Fetch, HeaderMap), WebError> {
        self.policy.check(&url)?;
        let request = self
            .client
            .get(url.clone())
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.8",
            )
            .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9");
        let request = self.attach_identity(request, &url);
        let mut response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                let fetch = Fetch::NetworkError {
                    url,
                    message: network_message(&error),
                };
                return Ok((fetch, HeaderMap::new()));
            }
        };

        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let _ = self.absorb_identity(&headers);
        let mut body = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if body.len() + chunk.len() > MAX_BODY_BYTES {
                        let fetch = Fetch::TooLarge {
                            url,
                            limit: MAX_BODY_BYTES,
                            observed: body.len() + chunk.len(),
                        };
                        return Ok((fetch, headers));
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    let fetch = Fetch::NetworkError {
                        url,
                        message: network_message(&error),
                    };
                    return Ok((fetch, headers));
                }
            }
        }

        let fetch = classify(&url, status, &headers, &body);
        Ok((fetch, headers))
    }

    /// GET a media asset (cover, avatar) with the same host policy but no
    /// identity cookie: CDN requests never carry page-session state.
    pub async fn get_asset(&self, url: Url) -> Result<AssetFetch, WebError> {
        self.policy.check(&url)?;
        let request = self
            .client
            .get(url.clone())
            .header(
                ACCEPT,
                "image/jpeg,image/png,image/webp,image/*;q=0.8,*/*;q=0.5",
            )
            .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9");
        let mut response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                return Ok(AssetFetch::NetworkError {
                    url,
                    message: network_message(&error),
                });
            }
        };
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let content_type = headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or(value).trim().to_owned());
        let mut body = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if body.len() + chunk.len() > MAX_ASSET_BYTES {
                        return Ok(AssetFetch::TooLarge {
                            url,
                            limit: MAX_ASSET_BYTES,
                            observed: body.len() + chunk.len(),
                        });
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    return Ok(AssetFetch::NetworkError {
                        url,
                        message: network_message(&error),
                    });
                }
            }
        }
        Ok(classify_asset(&url, status, &headers, content_type, &body))
    }

    /// GET a media segment with an optional `Range: bytes=N-` resume, a hard
    /// byte cap and cooperative cancellation.
    ///
    /// Media URLs signed by the recommend API live on `tiktok.com` and answer
    /// 403 unless the in-memory signing session cookie and referer are sent,
    /// so those headers are attached only for `tiktok.com` hosts. CDN and
    /// loopback requests never carry the page session. A `206` is only
    /// treated as resumable when its `Content-Range` start matches
    /// `resume_from`; anything else is surfaced as a full replacement body so
    /// the caller can restart rather than splice corrupt media.
    pub async fn get_media(
        &self,
        url: Url,
        resume_from: u64,
        limits: MediaLimits,
        cancelled: &AtomicBool,
    ) -> Result<MediaFetch, WebError> {
        self.get_media_range_inner(url, resume_from, None, limits, cancelled)
            .await
    }

    /// GET an explicit byte span. With `end_exclusive = None` the request is
    /// open-ended (`Range: bytes=start-`). With `Some(end)` it asks for
    /// `Range: bytes=start-(end-1)`. The same 206/200 classification and caps
    /// as [`Self::get_media`] apply.
    pub async fn get_media_range(
        &self,
        url: Url,
        start: u64,
        end_exclusive: Option<u64>,
        limits: MediaLimits,
        cancelled: &AtomicBool,
    ) -> Result<MediaFetch, WebError> {
        if let Some(end) = end_exclusive
            && end <= start
        {
            return Ok(MediaFetch::Http { url, status: 416 });
        }
        self.get_media_range_inner(url, start, end_exclusive, limits, cancelled)
            .await
    }

    async fn get_media_range_inner(
        &self,
        url: Url,
        resume_from: u64,
        end_exclusive: Option<u64>,
        limits: MediaLimits,
        cancelled: &AtomicBool,
    ) -> Result<MediaFetch, WebError> {
        self.policy.check(&url)?;
        if limits.max_bytes == 0 {
            return Ok(MediaFetch::TooLarge {
                url,
                limit: 0,
                observed: 0,
            });
        }

        let request = self
            .client
            .get(url.clone())
            .header(
                ACCEPT,
                "video/mp4,video/*;q=0.9,application/octet-stream;q=0.8,*/*;q=0.5",
            )
            .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9");
        let range = match end_exclusive {
            Some(end) => Some(format!("bytes={}-{}", resume_from, end - 1)),
            None if resume_from > 0 => Some(format!("bytes={resume_from}-")),
            None => None,
        };
        let request = match range {
            Some(value) => request.header(RANGE, value),
            None => request,
        };
        let request = self.attach_media_session(request, &url).await;

        let mut response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                return Ok(MediaFetch::NetworkError {
                    url,
                    message: network_message(&error),
                });
            }
        };
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let content_type = headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or(value).trim().to_owned());

        let mut body = Vec::new();
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(MediaFetch::Cancelled {
                    url,
                    bytes: body.len(),
                });
            }
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    let observed = body.len().saturating_add(chunk.len());
                    if observed > limits.max_bytes {
                        return Ok(MediaFetch::TooLarge {
                            url,
                            limit: limits.max_bytes,
                            observed,
                        });
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    let resumed = status == 206
                        && resume_from > 0
                        && range_start(&headers) == Some(resume_from);
                    return Ok(MediaFetch::Interrupted {
                        url,
                        status,
                        bytes: body,
                        resumed,
                        message: network_message(&error),
                    });
                }
            }
        }

        Ok(classify_media(
            &url,
            status,
            &headers,
            content_type,
            body,
            resume_from,
        ))
    }
}

/// The classified outcome of one bounded media GET.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaFetch {
    Ok {
        url: Url,
        status: u16,
        content_type: Option<String>,
        bytes: Vec<u8>,
        /// True only when a `206` continued exactly at the requested offset.
        resumed: bool,
        /// Total file size when the server disclosed it.
        total: Option<u64>,
        /// Inclusive range start from `Content-Range` on a `206`.
        range_start: Option<u64>,
        /// Inclusive range end from `Content-Range` on a `206`.
        range_end: Option<u64>,
    },
    /// The stream broke after some bytes arrived; those bytes are retained so
    /// the caller can resume with a `Range` request instead of restarting.
    Interrupted {
        url: Url,
        status: u16,
        bytes: Vec<u8>,
        resumed: bool,
        message: &'static str,
    },
    /// The caller's cancellation flag was set; no further bytes were read.
    Cancelled {
        url: Url,
        bytes: usize,
    },
    Challenge {
        url: Url,
        bytes: usize,
    },
    RateLimited {
        url: Url,
        status: u16,
        retry_after: Option<u64>,
    },
    Http {
        url: Url,
        status: u16,
    },
    Redirect {
        url: Url,
        status: u16,
        location: Option<String>,
    },
    Empty {
        url: Url,
        status: u16,
    },
    TooLarge {
        url: Url,
        limit: usize,
        observed: usize,
    },
    NetworkError {
        url: Url,
        message: &'static str,
    },
}

impl MediaFetch {
    pub fn url(&self) -> &Url {
        match self {
            MediaFetch::Ok { url, .. }
            | MediaFetch::Interrupted { url, .. }
            | MediaFetch::Cancelled { url, .. }
            | MediaFetch::Challenge { url, .. }
            | MediaFetch::RateLimited { url, .. }
            | MediaFetch::Http { url, .. }
            | MediaFetch::Redirect { url, .. }
            | MediaFetch::Empty { url, .. }
            | MediaFetch::TooLarge { url, .. }
            | MediaFetch::NetworkError { url, .. } => url,
        }
    }
}

fn classify_media(
    url: &Url,
    status: u16,
    headers: &HeaderMap,
    content_type: Option<String>,
    body: Vec<u8>,
    resume_from: u64,
) -> MediaFetch {
    if is_waf_challenge(&body) {
        return MediaFetch::Challenge {
            url: url.clone(),
            bytes: body.len(),
        };
    }
    if (300..400).contains(&status) {
        let location = headers
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        return MediaFetch::Redirect {
            url: url.clone(),
            status,
            location,
        };
    }
    if status == 429 {
        return MediaFetch::RateLimited {
            url: url.clone(),
            status,
            retry_after: retry_after(headers),
        };
    }
    if !(200..300).contains(&status) {
        // 403, 404, 416: the caller decides between restart and fallback.
        return MediaFetch::Http {
            url: url.clone(),
            status,
        };
    }
    if body.iter().all(u8::is_ascii_whitespace) {
        return MediaFetch::Empty {
            url: url.clone(),
            status,
        };
    }
    let range = if status == 206 {
        parse_content_range(headers)
    } else {
        None
    };
    let resumed =
        status == 206 && resume_from > 0 && range.is_some_and(|(start, _, _)| start == resume_from);
    let total = if status == 206 {
        range.and_then(|(_, _, total)| total)
    } else {
        content_length(headers)
    };
    MediaFetch::Ok {
        url: url.clone(),
        status,
        content_type,
        bytes: body,
        resumed,
        total,
        range_start: range.map(|(start, _, _)| start),
        range_end: range.map(|(_, end, _)| end),
    }
}

/// Parse `Content-Range: bytes <start>-<end>/<total>` into
/// `(start, inclusive end, total)`. `*` for the total is reported as `None`.
fn parse_content_range(headers: &HeaderMap) -> Option<(u64, u64, Option<u64>)> {
    let value = headers.get(CONTENT_RANGE)?.to_str().ok()?.trim();
    let rest = value.strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start = start.trim().parse::<u64>().ok()?;
    let end = end.trim().parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    let total = total.trim();
    let total = if total == "*" {
        None
    } else {
        Some(total.parse::<u64>().ok()?)
    };
    Some((start, end, total))
}

fn range_start(headers: &HeaderMap) -> Option<u64> {
    parse_content_range(headers).map(|(start, _, _)| start)
}

#[cfg(test)]
fn content_range_total(headers: &HeaderMap) -> Option<u64> {
    parse_content_range(headers).and_then(|(_, _, total)| total)
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

/// The classified outcome of one media GET.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetFetch {
    Ok {
        url: Url,
        status: u16,
        content_type: Option<String>,
        bytes: Vec<u8>,
    },
    Challenge {
        url: Url,
        bytes: usize,
    },
    RateLimited {
        url: Url,
        status: u16,
        retry_after: Option<u64>,
    },
    Http {
        url: Url,
        status: u16,
    },
    Redirect {
        url: Url,
        status: u16,
        location: Option<String>,
    },
    Empty {
        url: Url,
        status: u16,
    },
    TooLarge {
        url: Url,
        limit: usize,
        observed: usize,
    },
    NetworkError {
        url: Url,
        message: &'static str,
    },
}

impl AssetFetch {
    pub fn url(&self) -> &Url {
        match self {
            AssetFetch::Ok { url, .. }
            | AssetFetch::Challenge { url, .. }
            | AssetFetch::RateLimited { url, .. }
            | AssetFetch::Http { url, .. }
            | AssetFetch::Redirect { url, .. }
            | AssetFetch::Empty { url, .. }
            | AssetFetch::TooLarge { url, .. }
            | AssetFetch::NetworkError { url, .. } => url,
        }
    }
}

fn classify_asset(
    url: &Url,
    status: u16,
    headers: &HeaderMap,
    content_type: Option<String>,
    body: &[u8],
) -> AssetFetch {
    if is_waf_challenge(body) {
        return AssetFetch::Challenge {
            url: url.clone(),
            bytes: body.len(),
        };
    }
    if (300..400).contains(&status) {
        let location = headers
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        return AssetFetch::Redirect {
            url: url.clone(),
            status,
            location,
        };
    }
    if status == 429 {
        return AssetFetch::RateLimited {
            url: url.clone(),
            status,
            retry_after: retry_after(headers),
        };
    }
    if !(200..300).contains(&status) {
        return AssetFetch::Http {
            url: url.clone(),
            status,
        };
    }
    if body.iter().all(u8::is_ascii_whitespace) {
        return AssetFetch::Empty {
            url: url.clone(),
            status,
        };
    }
    AssetFetch::Ok {
        url: url.clone(),
        status,
        content_type,
        bytes: body.to_vec(),
    }
}

/// Build `/foryou` on `base`.
pub fn foryou_url(base: &Url) -> Result<Url, WebError> {
    base.join("/foryou").map_err(|_| WebError::InvalidRoute)
}

fn valid_handle(handle: &str) -> bool {
    let handle = handle.trim().trim_start_matches('@');
    !handle.is_empty()
        && handle.len() <= 64
        && handle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Build `/@handle` on `base`.
pub fn profile_url(base: &Url, handle: &str) -> Result<Url, WebError> {
    if !valid_handle(handle) {
        return Err(WebError::InvalidRoute);
    }
    let handle = handle.trim().trim_start_matches('@');
    base.join(&format!("/@{handle}"))
        .map_err(|_| WebError::InvalidRoute)
}

/// Build `/oembed?url=<target>` on `base`.
pub fn oembed_url(base: &Url, target: &Url) -> Result<Url, WebError> {
    if !is_tiktok_host(target.host_str().unwrap_or_default()) {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base.join("/oembed").map_err(|_| WebError::InvalidRoute)?;
    url.query_pairs_mut().append_pair("url", target.as_str());
    Ok(url)
}

/// Build `/api/comment/list/` for one item.
pub fn comments_url(base: &Url, aweme_id: &str, cursor: Option<u64>) -> Result<Url, WebError> {
    if !valid_id(aweme_id) {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base
        .join("/api/comment/list/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("aid", "1988");
        query.append_pair("aweme_id", aweme_id);
        query.append_pair("count", "20");
        query.append_pair("cursor", &cursor.unwrap_or(0).to_string());
    }
    Ok(url)
}

/// Build `/api/comment/list/reply/` for one comment thread.
pub fn replies_url(
    base: &Url,
    aweme_id: &str,
    comment_id: &str,
    cursor: Option<u64>,
) -> Result<Url, WebError> {
    if !valid_id(aweme_id) || !valid_id(comment_id) {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base
        .join("/api/comment/list/reply/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("aid", "1988");
        query.append_pair("item_id", aweme_id);
        query.append_pair("comment_id", comment_id);
        query.append_pair("count", "20");
        query.append_pair("cursor", &cursor.unwrap_or(0).to_string());
    }
    Ok(url)
}

/// Build `/api/search/general/full/` for a signed search query.
///
/// The query is trimmed, bounded to 200 characters and rejected if it contains
/// control characters. Spaces and non-ASCII characters are form-encoded by
/// `query_pairs_mut`, matching the URL shapes the browser signs.
pub fn search_url(
    base: &Url,
    keyword: &str,
    cursor: Option<u64>,
    count: u32,
) -> Result<Url, WebError> {
    let keyword = keyword.trim();
    if keyword.is_empty() || keyword.chars().count() > 200 || keyword.chars().any(char::is_control)
    {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base
        .join("/api/search/general/full/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("aid", "1988")
            .append_pair("keyword", keyword)
            .append_pair("count", &count.clamp(1, 30).to_string())
            .append_pair("cursor", &cursor.unwrap_or(0).to_string())
            .append_pair("search_source", "normal_search")
            .append_pair("device_platform", "web_pc");
    }
    Ok(url)
}

/// Build `/api/search/suggest/guide/` for a keyword. The public route returns
/// the same trending list for most keywords.
pub fn suggestions_url(base: &Url, keyword: &str) -> Result<Url, WebError> {
    let mut url = base
        .join("/api/search/suggest/guide/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("aid", "1988");
        query.append_pair("keyword", keyword);
    }
    Ok(url)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit())
}

fn valid_sec_uid(sec_uid: &str) -> bool {
    let sec_uid = sec_uid.trim();
    !sec_uid.is_empty()
        && sec_uid.len() <= 512
        && sec_uid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'='))
}

/// Build `/api/following/item_list/` for the authenticated Following feed.
pub fn following_feed_url(base: &Url, cursor: Option<u64>, count: u32) -> Result<Url, WebError> {
    let mut url = base
        .join("/api/following/item_list/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("aid", "1988")
            .append_pair("count", &count.max(1).to_string())
            .append_pair("cursor", &cursor.unwrap_or(0).to_string())
            .append_pair("coverFormat", "2")
            .append_pair("device_platform", "web_pc");
    }
    Ok(url)
}

/// Build `/api/user/detail/` for a public profile.
pub fn profile_detail_url(base: &Url, handle: &str) -> Result<Url, WebError> {
    if !valid_handle(handle) {
        return Err(WebError::InvalidRoute);
    }
    let handle = handle.trim().trim_start_matches('@');
    let mut url = base
        .join("/api/user/detail/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("aid", "1988")
            .append_pair("uniqueId", handle);
    }
    Ok(url)
}

/// Build `/api/post/item_list/` for a profile's videos.
pub fn post_list_url(
    base: &Url,
    sec_uid: &str,
    cursor: Option<u64>,
    count: u32,
) -> Result<Url, WebError> {
    if !valid_sec_uid(sec_uid) {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base
        .join("/api/post/item_list/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("aid", "1988")
            .append_pair("count", &count.max(1).to_string())
            .append_pair("cursor", &cursor.unwrap_or(0).to_string())
            .append_pair("secUid", sec_uid.trim())
            .append_pair("coverFormat", "2");
    }
    Ok(url)
}

/// Build `/api/commit/item/digg/` (like when `liked` is true, unlike when false).
pub fn like_url(base: &Url, aweme_id: &str, liked: bool) -> Result<Url, WebError> {
    if !valid_id(aweme_id) {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base
        .join("/api/commit/item/digg/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("aid", "1988")
            .append_pair("aweme_id", aweme_id)
            .append_pair("type", if liked { "1" } else { "0" });
    }
    Ok(url)
}

/// Build `/api/commit/follow/user/` (follow when `follow` is true).
pub fn follow_url(base: &Url, user_id: &str, sec_uid: &str, follow: bool) -> Result<Url, WebError> {
    if !valid_id(user_id) || !valid_sec_uid(sec_uid) {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base
        .join("/api/commit/follow/user/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("aid", "1988")
            .append_pair("user_id", user_id)
            .append_pair("sec_user_id", sec_uid.trim())
            .append_pair("type", if follow { "1" } else { "0" })
            .append_pair("from", "0")
            .append_pair("from_pre", "0");
    }
    Ok(url)
}

/// Build `/api/item/collect/` (bookmark when `collect` is true).
pub fn collect_url(base: &Url, aweme_id: &str, collect: bool) -> Result<Url, WebError> {
    if !valid_id(aweme_id) {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base
        .join("/api/item/collect/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("aid", "1988")
            .append_pair("aweme_id", aweme_id)
            .append_pair("action", if collect { "1" } else { "0" });
    }
    Ok(url)
}

/// Build `/api/comment/publish/` for a comment.
pub fn comment_publish_url(base: &Url, aweme_id: &str, text: &str) -> Result<Url, WebError> {
    if !valid_id(aweme_id) || text.trim().is_empty() || text.len() > 2400 {
        return Err(WebError::InvalidRoute);
    }
    let mut url = base
        .join("/api/comment/publish/")
        .map_err(|_| WebError::InvalidRoute)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("aid", "1988")
            .append_pair("aweme_id", aweme_id)
            .append_pair("text", text)
            .append_pair("text_extra", "[]");
    }
    Ok(url)
}

/// The default production origin.
pub fn web_origin() -> Url {
    Url::parse(WEB_ORIGIN).expect("static origin URL")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header_regex, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn fixture(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/web")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
    }

    fn url(input: &str) -> Url {
        Url::parse(input).expect("url")
    }

    #[test]
    fn the_captured_stub_is_a_challenge_even_with_status_200() {
        let body = fixture("root_browser.body.txt");
        assert_eq!(body.len(), WAF_STUB_BYTES);
        let outcome = classify(
            &url("https://www.tiktok.com/foryou"),
            200,
            &HeaderMap::new(),
            &body,
        );
        assert_eq!(
            outcome,
            Fetch::Challenge {
                url: url("https://www.tiktok.com/foryou"),
                bytes: WAF_STUB_BYTES,
            }
        );
    }

    #[test]
    fn a_real_page_is_not_mistaken_for_a_challenge() {
        let body = fixture("foryou.body.txt");
        let outcome = classify(
            &url("https://www.tiktok.com/foryou"),
            200,
            &HeaderMap::new(),
            &body,
        );
        match outcome {
            Fetch::Ok { body, status, .. } => {
                assert_eq!(status, 200);
                assert!(body.contains(ISLAND_MARKER_FOR_TEST));
            }
            other => panic!("expected a page, got {other:?}"),
        }
    }

    const ISLAND_MARKER_FOR_TEST: &str = "__UNIVERSAL_DATA_FOR_REHYDRATION__";

    #[test]
    fn a_short_slardar_body_is_not_assumed_to_be_the_stub() {
        let body = b"<html>SlardarWAF</html>";
        assert!(!is_waf_challenge(body));
        assert!(matches!(
            classify(
                &url("https://www.tiktok.com/"),
                200,
                &HeaderMap::new(),
                body
            ),
            Fetch::Ok { .. }
        ));
    }

    #[test]
    fn redirects_are_surfaced_not_followed() {
        let mut headers = HeaderMap::new();
        headers.insert(LOCATION, "/login".parse().expect("header"));
        let outcome = classify(&url("https://www.tiktok.com/foryou"), 302, &headers, b"");
        assert_eq!(
            outcome,
            Fetch::Redirect {
                url: url("https://www.tiktok.com/foryou"),
                status: 302,
                location: Some("/login".to_owned()),
            }
        );
    }

    #[test]
    fn non_2xx_and_empty_are_distinct_states() {
        assert!(matches!(
            classify(
                &url("https://www.tiktok.com/x"),
                500,
                &HeaderMap::new(),
                b"oops"
            ),
            Fetch::Http { status: 500, .. }
        ));
        assert!(matches!(
            classify(
                &url("https://www.tiktok.com/x"),
                200,
                &HeaderMap::new(),
                b" \n\t"
            ),
            Fetch::Empty { status: 200, .. }
        ));
    }

    #[test]
    fn oversized_bodies_are_discarded_before_string_work() {
        let body = vec![b'a'; MAX_BODY_BYTES + 1];
        assert!(matches!(
            classify(&url("https://www.tiktok.com/"), 200, &HeaderMap::new(), &body),
            Fetch::TooLarge { observed, limit, .. }
                if observed == MAX_BODY_BYTES + 1 && limit == MAX_BODY_BYTES
        ));
    }

    #[test]
    fn host_policy_is_an_allow_list_not_a_deny_list() {
        let strict = HostPolicy::STRICT;
        for allowed in [
            "https://tiktok.com/",
            "https://www.tiktok.com/foryou",
            "https://api.tiktok.com/",
        ] {
            assert!(strict.check(&url(allowed)).is_ok(), "{allowed}");
        }
        for denied in [
            "https://evil.example.com/",
            "https://tiktok.com.evil.example/",
            "http://www.tiktok.com/foryou",
        ] {
            assert!(strict.check(&url(denied)).is_err(), "{denied}");
        }
        assert!(strict.check(&url("http://127.0.0.1:1234/")).is_err());
        assert!(
            HostPolicy::permitting_loopback()
                .check(&url("http://127.0.0.1:1234/"))
                .is_ok()
        );
    }

    #[tokio::test]
    async fn wiremock_serves_the_saved_foryou_page() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/foryou"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(fixture("foryou.body.txt")))
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get(url(&format!("{}/foryou", server.uri())))
            .await
            .expect("fetch");
        match outcome {
            Fetch::Ok { body, .. } => {
                assert!(body.contains(ISLAND_MARKER_FOR_TEST));
                assert!(body.len() > 400_000);
            }
            other => panic!("expected a page, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn wiremock_serves_the_challenge_with_http_200() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/foryou"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(fixture("root_browser.body.txt")),
            )
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get(url(&format!("{}/foryou", server.uri())))
            .await
            .expect("fetch");
        assert_eq!(
            outcome,
            Fetch::Challenge {
                url: url(&format!("{}/foryou", server.uri())),
                bytes: WAF_STUB_BYTES,
            }
        );
    }

    #[tokio::test]
    async fn wiremock_redirect_is_reported_without_a_second_request() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/foryou"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", "https://www.tiktok.com/login"),
            )
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get(url(&format!("{}/foryou", server.uri())))
            .await
            .expect("fetch");
        assert!(matches!(
            outcome,
            Fetch::Redirect {
                status: 302,
                location: Some(ref location),
                ..
            } if location == "https://www.tiktok.com/login"
        ));
    }

    #[tokio::test]
    async fn wiremock_http_error_is_not_a_page() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/missing"))
            .respond_with(ResponseTemplate::new(404).set_body_string("nope"))
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get(url(&format!("{}/missing", server.uri())))
            .await
            .expect("fetch");
        assert!(matches!(outcome, Fetch::Http { status: 404, .. }));
    }

    #[test]
    fn rate_limit_is_its_own_state_with_retry_after() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, "120".parse().expect("header"));
        let outcome = classify(
            &url("https://www.tiktok.com/api/comment/list/"),
            429,
            &headers,
            b"slow down",
        );
        assert_eq!(
            outcome,
            Fetch::RateLimited {
                url: url("https://www.tiktok.com/api/comment/list/"),
                status: 429,
                retry_after: Some(120),
            }
        );
        assert_eq!(outcome.status(), Some(429));
    }

    #[test]
    fn malformed_retry_after_is_dropped_not_guessed() {
        let mut headers = HeaderMap::new();
        headers.insert(
            RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:00 GMT".parse().expect("header"),
        );
        match classify(&url("https://www.tiktok.com/x"), 429, &headers, b"x") {
            Fetch::RateLimited { retry_after, .. } => assert_eq!(retry_after, None),
            other => panic!("expected RateLimited, got {other:?}"),
        }
    }

    #[test]
    fn host_policy_allows_tiktok_and_cdn_hosts_only() {
        let strict = HostPolicy::STRICT;
        for allowed in [
            "https://www.tiktok.com/foryou",
            "https://p16-common-sign.tiktokcdn.com/x.jpeg",
            "https://v19.tiktokcdn-us.com/x",
            "https://x.tiktokcdn-eu.com/x",
            "https://x.tiktokcdn-in.com/x",
            "https://sf16-website-login.ttwstatic.com/x.js",
            "https://v16m.tiktokv.com/x.mp4",
        ] {
            assert!(strict.check(&url(allowed)).is_ok(), "{allowed}");
        }
        for denied in [
            "https://evil.example.com/",
            "https://tiktok.com.evil.example/",
            "https://evil-tiktokcdn.com/",
            "http://p16-common-sign.tiktokcdn.com/x.jpeg",
        ] {
            assert!(strict.check(&url(denied)).is_err(), "{denied}");
        }
    }

    #[test]
    fn route_builders_shape_every_phase_two_route() {
        let base = url("https://www.tiktok.com");
        let foryou = foryou_url(&base).expect("foryou");
        assert_eq!(foryou.as_str(), "https://www.tiktok.com/foryou");

        let profile = profile_url(&base, "@tiktok").expect("profile");
        assert_eq!(profile.as_str(), "https://www.tiktok.com/@tiktok");
        assert!(profile_url(&base, "bad/handle").is_err());
        assert!(profile_url(&base, "").is_err());

        let target = url("https://www.tiktok.com/@tiktok/video/6718335390845095173");
        let oembed = oembed_url(&base, &target).expect("oembed");
        assert_eq!(oembed.path(), "/oembed");
        let query: Vec<(String, String)> = oembed.query_pairs().into_owned().collect();
        assert_eq!(query, vec![("url".to_owned(), target.to_string())]);
        assert!(oembed_url(&base, &url("https://evil.example/x")).is_err());

        let comments = comments_url(&base, "7697248772358769938", Some(5)).expect("comments");
        assert_eq!(comments.path(), "/api/comment/list/");
        let query: std::collections::HashMap<String, String> =
            comments.query_pairs().into_owned().collect();
        assert_eq!(query["aweme_id"], "7697248772358769938");
        assert_eq!(query["cursor"], "5");
        assert_eq!(query["aid"], "1988");
        assert!(comments_url(&base, "not-an-id", None).is_err());

        let replies =
            replies_url(&base, "7697248772358769938", "7697540261115052806", None).expect("reply");
        assert_eq!(replies.path(), "/api/comment/list/reply/");
        let query: std::collections::HashMap<String, String> =
            replies.query_pairs().into_owned().collect();
        assert_eq!(query["item_id"], "7697248772358769938");
        assert_eq!(query["comment_id"], "7697540261115052806");

        let suggest = suggestions_url(&base, "cat").expect("suggest");
        assert_eq!(suggest.path(), "/api/search/suggest/guide/");
        assert!(suggest.query().unwrap_or_default().contains("keyword=cat"));

        let search = search_url(&base, "  mèo con  ", Some(7), 100).expect("search");
        assert_eq!(search.path(), "/api/search/general/full/");
        let query: std::collections::HashMap<String, String> =
            search.query_pairs().into_owned().collect();
        assert_eq!(query["aid"], "1988");
        assert_eq!(query["keyword"], "mèo con");
        assert_eq!(query["count"], "30");
        assert_eq!(query["cursor"], "7");
        assert_eq!(query["search_source"], "normal_search");
        assert_eq!(query["device_platform"], "web_pc");
        // The decoded pairs carry the exact trimmed keyword regardless of the
        // form encoding used for spaces in the raw query.
        assert!(
            search.as_str().contains("m%C3%A8o+con") || search.as_str().contains("m%C3%A8o%20con")
        );
        let low = search_url(&base, "cat", None, 0).expect("low count");
        let query: std::collections::HashMap<String, String> =
            low.query_pairs().into_owned().collect();
        assert_eq!(query["count"], "1");
        assert_eq!(query["cursor"], "0");
        assert!(search_url(&base, "   ", None, 10).is_err());
        assert!(search_url(&base, &"a".repeat(201), None, 10).is_err());
        assert!(search_url(&base, "line\nbreak", None, 10).is_err());
    }

    #[tokio::test]
    async fn wiremock_429_is_reported_with_retry_after() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/comment/list/"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "90")
                    .set_body_string("too many"),
            )
            .mount(&server)
            .await;
        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get(url(&format!("{}/api/comment/list/", server.uri())))
            .await
            .expect("fetch");
        assert!(matches!(
            outcome,
            Fetch::RateLimited {
                status: 429,
                retry_after: Some(90),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn transport_failure_maps_to_network_error_without_leaking_url() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("addr");
        drop(listener);
        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get(url(&format!(
                "http://{address}/foryou?x_signature=super-secret"
            )))
            .await
            .expect("classification, not policy error");
        match outcome {
            Fetch::NetworkError { message, .. } => {
                assert!(!message.contains("secret"));
                assert!(!message.contains("127.0.0.1"));
            }
            other => panic!("expected NetworkError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn wiremock_assets_fetch_bytes_with_content_type_and_limits() {
        let server = MockServer::start().await;
        let jpeg = fixture("foryou.body.txt")[..64].to_vec();
        Mock::given(method("GET"))
            .and(path("/cover.jpg"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/jpeg; charset=binary")
                    .set_body_bytes(jpeg.clone()),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/challenge.jpg"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(fixture("root_browser.body.txt")),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/huge.jpg"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(vec![b'a'; MAX_ASSET_BYTES + 1]),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/limited.jpg"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "30"))
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let ok = client
            .get_asset(url(&format!("{}/cover.jpg", server.uri())))
            .await
            .expect("asset");
        match ok {
            AssetFetch::Ok {
                status,
                content_type,
                bytes,
                ..
            } => {
                assert_eq!(status, 200);
                assert_eq!(content_type.as_deref(), Some("image/jpeg"));
                assert_eq!(bytes, jpeg);
            }
            other => panic!("expected Ok, got {other:?}"),
        }

        let challenge = client
            .get_asset(url(&format!("{}/challenge.jpg", server.uri())))
            .await
            .expect("asset");
        assert!(matches!(challenge, AssetFetch::Challenge { .. }));

        let huge = client
            .get_asset(url(&format!("{}/huge.jpg", server.uri())))
            .await
            .expect("asset");
        assert!(matches!(
            huge,
            AssetFetch::TooLarge { limit, observed, .. }
                if limit == MAX_ASSET_BYTES && observed == MAX_ASSET_BYTES + 1
        ));

        let limited = client
            .get_asset(url(&format!("{}/limited.jpg", server.uri())))
            .await
            .expect("asset");
        assert!(matches!(
            limited,
            AssetFetch::RateLimited {
                status: 429,
                retry_after: Some(30),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn identity_is_captured_reused_and_never_sent_to_assets() {
        let server = MockServer::start().await;
        let issued = "issued-identity-abc";
        Mock::given(method("GET"))
            .and(path("/start"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header(
                        "set-cookie",
                        format!("{IDENTITY_COOKIE}={issued}; Path=/; HttpOnly"),
                    )
                    .set_body_string("hello"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/next"))
            .and(header_regex("cookie", issued))
            .respond_with(ResponseTemplate::new(200).set_body_string("authorized"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/cover.jpg"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/jpeg")
                    .set_body_bytes(vec![1, 2, 3]),
            )
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        assert_eq!(client.identity(), None);
        let first = client
            .get(url(&format!("{}/start", server.uri())))
            .await
            .expect("fetch");
        assert!(matches!(first, Fetch::Ok { .. }));
        assert_eq!(client.identity().as_deref(), Some(issued));

        let second = client
            .get(url(&format!("{}/next", server.uri())))
            .await
            .expect("fetch");
        assert!(matches!(second, Fetch::Ok { .. }), "cookie was not reused");

        let asset = client
            .get_asset(url(&format!("{}/cover.jpg", server.uri())))
            .await
            .expect("asset");
        assert!(matches!(asset, AssetFetch::Ok { .. }));
        let requests = server.received_requests().await.expect("requests");
        let cover = requests
            .iter()
            .find(|request| request.url.path() == "/cover.jpg")
            .expect("cover request");
        assert!(
            !cover.headers.contains_key("cookie"),
            "CDN/media request carried the page identity"
        );
    }

    #[tokio::test]
    async fn saved_identity_is_attached_to_page_requests() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/foryou"))
            .and(header_regex("cookie", "saved-identity-xyz"))
            .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
            .mount(&server)
            .await;
        let client = WebClient::with_identity(
            HostPolicy::permitting_loopback(),
            Some("saved-identity-xyz".to_owned()),
        )
        .expect("client");
        let outcome = client
            .get(url(&format!("{}/foryou", server.uri())))
            .await
            .expect("fetch");
        assert!(matches!(outcome, Fetch::Ok { .. }));
    }

    #[tokio::test]
    async fn media_range_resume_uses_206_and_reports_the_total() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v.mp4"))
            .and(wiremock::matchers::header("range", "bytes=100-"))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-type", "video/mp4")
                    .insert_header("content-range", "bytes 100-199/200")
                    .set_body_bytes(vec![7_u8; 100]),
            )
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get_media(
                url(&format!("{}/v.mp4", server.uri())),
                100,
                MediaLimits::DEFAULT,
                &AtomicBool::new(false),
            )
            .await
            .expect("media");
        match outcome {
            MediaFetch::Ok {
                status,
                bytes,
                resumed,
                total,
                content_type,
                ..
            } => {
                assert_eq!(status, 206);
                assert_eq!(bytes.len(), 100);
                assert_eq!(bytes, vec![7_u8; 100]);
                assert!(resumed);
                assert_eq!(total, Some(200));
                assert_eq!(content_type.as_deref(), Some("video/mp4"));
            }
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn media_explicit_range_requests_a_bounded_span_and_reports_it() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v.mp4"))
            .and(wiremock::matchers::header("range", "bytes=100-199"))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-type", "video/mp4")
                    .insert_header("content-range", "bytes 100-199/200")
                    .set_body_bytes(vec![7_u8; 100]),
            )
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get_media_range(
                url(&format!("{}/v.mp4", server.uri())),
                100,
                Some(200),
                MediaLimits::DEFAULT,
                &AtomicBool::new(false),
            )
            .await
            .expect("media");
        match outcome {
            MediaFetch::Ok {
                status,
                bytes,
                total,
                range_start,
                range_end,
                ..
            } => {
                assert_eq!(status, 206);
                assert_eq!(bytes, vec![7_u8; 100]);
                assert_eq!(total, Some(200));
                assert_eq!(range_start, Some(100));
                assert_eq!(range_end, Some(199));
            }
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn media_open_ended_range_and_invalid_span() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v.mp4"))
            .and(wiremock::matchers::header("range", "bytes=500-"))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-type", "video/mp4")
                    .insert_header("content-range", "bytes 500-599/1000")
                    .set_body_bytes(vec![4_u8; 100]),
            )
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get_media_range(
                url(&format!("{}/v.mp4", server.uri())),
                500,
                None,
                MediaLimits::DEFAULT,
                &AtomicBool::new(false),
            )
            .await
            .expect("media");
        match outcome {
            MediaFetch::Ok {
                status,
                total,
                range_start,
                range_end,
                ..
            } => {
                assert_eq!(status, 206);
                assert_eq!(total, Some(1000));
                assert_eq!(range_start, Some(500));
                assert_eq!(range_end, Some(599));
            }
            other => panic!("expected Ok, got {other:?}"),
        }

        let invalid = client
            .get_media_range(
                url("https://v19.tiktokcdn.com/never-requested.mp4"),
                10,
                Some(10),
                MediaLimits::DEFAULT,
                &AtomicBool::new(false),
            )
            .await
            .expect("invalid span");
        assert!(
            matches!(invalid, MediaFetch::Http { status: 416, .. }),
            "{invalid:?}"
        );
    }

    #[tokio::test]
    async fn media_range_200_replaces_the_whole_file() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/full.mp4"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "video/mp4")
                    .set_body_bytes(vec![b'Z'; 60]),
            )
            .mount(&server)
            .await;
        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get_media_range(
                url(&format!("{}/full.mp4", server.uri())),
                20,
                Some(40),
                MediaLimits::DEFAULT,
                &AtomicBool::new(false),
            )
            .await
            .expect("media");
        match outcome {
            MediaFetch::Ok {
                status,
                bytes,
                total,
                range_start,
                range_end,
                ..
            } => {
                assert_eq!(status, 200);
                assert_eq!(bytes, vec![b'Z'; 60]);
                assert_eq!(total, Some(60));
                assert_eq!(range_start, None);
                assert_eq!(range_end, None);
            }
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn media_range_ignored_by_the_server_restarts_from_zero() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/full.mp4"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "video/mp4")
                    .set_body_bytes(vec![b'A'; 50]),
            )
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get_media(
                url(&format!("{}/full.mp4", server.uri())),
                10,
                MediaLimits::DEFAULT,
                &AtomicBool::new(false),
            )
            .await
            .expect("media");
        match outcome {
            MediaFetch::Ok {
                bytes,
                resumed,
                total,
                ..
            } => {
                assert_eq!(bytes.len(), 50);
                assert!(!resumed, "a 200 is a full replacement, not a resume");
                assert_eq!(total, Some(50));
            }
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn media_403_and_416_are_http_states() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/expired.mp4"))
            .respond_with(ResponseTemplate::new(403).set_body_string("expired"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/satisfied.mp4"))
            .respond_with(ResponseTemplate::new(416))
            .mount(&server)
            .await;

        let client = WebClient::for_tests().expect("client");
        for (path, expected) in [("/expired.mp4", 403_u16), ("/satisfied.mp4", 416)] {
            let outcome = client
                .get_media(
                    url(&format!("{}{path}", server.uri())),
                    5,
                    MediaLimits::DEFAULT,
                    &AtomicBool::new(false),
                )
                .await
                .expect("media");
            assert!(
                matches!(outcome, MediaFetch::Http { status, .. } if status == expected),
                "{path}: {outcome:?}"
            );
        }
    }

    #[tokio::test]
    async fn media_challenge_is_classified_even_with_http_200() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/challenge.mp4"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(fixture("root_browser.body.txt")),
            )
            .mount(&server)
            .await;
        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get_media(
                url(&format!("{}/challenge.mp4", server.uri())),
                0,
                MediaLimits::DEFAULT,
                &AtomicBool::new(false),
            )
            .await
            .expect("media");
        assert!(
            matches!(outcome, MediaFetch::Challenge { .. }),
            "{outcome:?}"
        );
    }

    #[tokio::test]
    async fn media_cancellation_stops_before_reading_the_body() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![1_u8; 1_000]))
            .mount(&server)
            .await;
        let client = WebClient::for_tests().expect("client");
        let cancelled = AtomicBool::new(true);
        let outcome = client
            .get_media(
                url(&format!("{}/v.mp4", server.uri())),
                0,
                MediaLimits::DEFAULT,
                &cancelled,
            )
            .await
            .expect("media");
        assert!(
            matches!(outcome, MediaFetch::Cancelled { bytes: 0, .. }),
            "{outcome:?}"
        );
    }

    #[tokio::test]
    async fn media_body_is_capped_before_buffering() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/huge.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![3_u8; 64]))
            .mount(&server)
            .await;
        let client = WebClient::for_tests().expect("client");
        let outcome = client
            .get_media(
                url(&format!("{}/huge.mp4", server.uri())),
                0,
                MediaLimits::with_max_bytes(16),
                &AtomicBool::new(false),
            )
            .await
            .expect("media");
        assert!(
            matches!(
                outcome,
                MediaFetch::TooLarge {
                    limit: 16,
                    observed: 64,
                    ..
                }
            ),
            "{outcome:?}"
        );
    }

    #[test]
    fn content_range_parser_accepts_only_bytes_ranges() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_RANGE, "bytes 0-9/100".parse().expect("header"));
        assert_eq!(range_start(&headers), Some(0));
        assert_eq!(content_range_total(&headers), Some(100));

        headers.insert(CONTENT_RANGE, "bytes 5-9/*".parse().expect("header"));
        assert_eq!(range_start(&headers), Some(5));
        assert_eq!(content_range_total(&headers), None);

        headers.insert(CONTENT_RANGE, "items 0-1/2".parse().expect("header"));
        assert_eq!(range_start(&headers), None);

        headers.insert(CONTENT_RANGE, "bytes nonsense".parse().expect("header"));
        assert_eq!(range_start(&headers), None);
    }
}

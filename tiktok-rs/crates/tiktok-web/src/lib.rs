//! Transport for `tiktok.com`, WAF classification, and the host allow-list.
//!
//! This crate is the only place that opens a socket to TikTok. It deliberately
//! has no signing, no cookie injection, and no retry-on-challenge behaviour.
//!
//! The classifier is the single most important function here. TikTok returns
//! the Slardar challenge with **HTTP 200**, so `status == 200` is not evidence
//! of a page. Callers must use [`classify`] (or [`WebClient::get`]) and handle
//! [`Fetch::Challenge`] as a terminal, documented state.

#![forbid(unsafe_code)]

use std::time::Duration;

pub use reqwest::Url;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, HeaderMap, LOCATION};

/// Upper bound on a response we are willing to buffer. The largest observed SSR
/// page is ~460 KB; 8 MiB leaves room for growth without allowing a memory bomb.
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Exact size of the challenge stub captured on 2026-12-14 (E01).
pub const WAF_STUB_BYTES: usize = 1_462;

/// Marker that is present in the challenge stub and absent from real pages.
pub const WAF_MARKER: &str = "SlardarWAF";

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// The classified outcome of one GET. There is no "success" boolean: a
/// challenge, an empty body and a 500 are three different states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetch {
    /// A full page (or a JSON body) that passed the challenge check.
    Page { url: Url, status: u16, body: String },
    /// The edge returned the JavaScript challenge. This is terminal for the
    /// caller; the client does not retry, solve, or forge anything.
    Challenge { url: Url, bytes: usize },
    /// HTTP 2xx with a blank body. Observed on some gated routes.
    Empty { url: Url, status: u16 },
    /// A non-2xx response that is not a redirect and not the challenge stub.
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
}

impl Fetch {
    pub fn url(&self) -> &Url {
        match self {
            Fetch::Page { url, .. }
            | Fetch::Challenge { url, .. }
            | Fetch::Empty { url, .. }
            | Fetch::Http { url, .. }
            | Fetch::Redirect { url, .. }
            | Fetch::TooLarge { url, .. } => url,
        }
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Fetch::Page { status, .. }
            | Fetch::Empty { status, .. }
            | Fetch::Http { status, .. }
            | Fetch::Redirect { status, .. } => Some(*status),
            Fetch::Challenge { .. } | Fetch::TooLarge { .. } => None,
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

/// Classify a response. The order is deliberate:
///
/// 1. oversized bodies are discarded before any string work;
/// 2. the challenge check runs on **any** status, because HTTP 200 lies;
/// 3. redirects are surfaced rather than followed;
/// 4. non-2xx becomes [`Fetch::Http`];
/// 5. a blank 2xx becomes [`Fetch::Empty`];
/// 6. everything else is a page.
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

    Fetch::Page {
        url: url.clone(),
        status,
        body: String::from_utf8_lossy(body).into_owned(),
    }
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
        let is_tiktok =
            host == "tiktok.com" || host == "www.tiktok.com" || host.ends_with(".tiktok.com");
        let is_loopback =
            self.allow_loopback && matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");

        if is_tiktok || is_loopback {
            Ok(())
        } else {
            Err(WebError::HostNotAllowed(host.to_owned()))
        }
    }
}

/// Transport and policy errors. A challenge is **not** an error: it is a
/// [`Fetch`] outcome, so callers must make an explicit decision about it.
#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("host not allowed: {0}")]
    HostNotAllowed(String),
    #[error("scheme not allowed: {0}")]
    SchemeNotAllowed(String),
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
}

/// A request policy plus a `reqwest` client.
///
/// The client has redirects disabled on purpose: a 3xx is information, and
/// following one could leave the allow-list without an explicit check.
#[derive(Clone)]
pub struct WebClient {
    client: reqwest::Client,
    policy: HostPolicy,
}

impl WebClient {
    /// The shipped client: TikTok hosts only, HTTPS only.
    pub fn new() -> Result<Self, WebError> {
        Self::with_policy(HostPolicy::STRICT)
    }

    /// Test-only: also permits `http://127.0.0.1` and `http://localhost`.
    pub fn for_tests() -> Result<Self, WebError> {
        Self::with_policy(HostPolicy::permitting_loopback())
    }

    pub fn with_policy(policy: HostPolicy) -> Result<Self, WebError> {
        let client = reqwest::Client::builder()
            .user_agent(DEFAULT_USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self { client, policy })
    }

    pub fn policy(&self) -> HostPolicy {
        self.policy
    }

    /// GET a URL and classify the body. The body is streamed and abandoned once
    /// it would exceed [`MAX_BODY_BYTES`].
    pub async fn get(&self, url: Url) -> Result<Fetch, WebError> {
        self.policy.check(&url)?;
        let response = self
            .client
            .get(url.clone())
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.8",
            )
            .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .send()
            .await?;

        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let mut response = response;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > MAX_BODY_BYTES {
                return Ok(Fetch::TooLarge {
                    url,
                    limit: MAX_BODY_BYTES,
                    observed: body.len() + chunk.len(),
                });
            }
            body.extend_from_slice(&chunk);
        }

        Ok(classify(&url, status, &headers, &body))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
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
            Fetch::Page { body, status, .. } => {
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
            Fetch::Page { .. }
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
            Fetch::Page { body, .. } => {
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
}

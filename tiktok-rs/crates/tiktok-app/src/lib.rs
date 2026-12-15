//! Application services: the seam between transport, parsing and the UI.
//!
//! Phase 0 implements the smallest useful service — a fixture-backed feed —
//! plus the mapping from a classified [`Fetch`] to a user-visible state. The
//! mapping is the important part: a WAF challenge becomes a documented
//! `Blocked` value, not a retry loop and not an empty feed.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use tiktok_core::{Availability, Barrier, Capability, CapabilityMap};
use tiktok_parser::{FeedPage, ParseError};
use tiktok_web::Fetch;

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
    #[error("the edge returned an empty body")]
    Empty,
    #[error("response too large: {observed} bytes > {limit}")]
    TooLarge { observed: usize, limit: usize },
}

/// Turn a classified response into a body, or into the state the UI renders.
///
/// This is deliberately a free function: it has no client, no clock and no
/// retry counter, so the mapping is trivial to test.
pub fn page_body(fetch: Fetch) -> Result<String, AppError> {
    match fetch {
        Fetch::Page { body, .. } => Ok(body),
        Fetch::Challenge { .. } => Err(AppError::Blocked {
            barrier: Barrier::WafChallenge,
            note: "the edge returned the JavaScript challenge; the client does not solve it",
        }),
        Fetch::Empty { .. } => Err(AppError::Empty),
        Fetch::Http { status, .. } => Err(AppError::Transport { status }),
        Fetch::Redirect { status, .. } => Err(AppError::Transport { status }),
        Fetch::TooLarge {
            observed, limit, ..
        } => Err(AppError::TooLarge { observed, limit }),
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
        Ok(tiktok_parser::parse_foryou_html(&html)?)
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
        let availability = self.map.availability(Capability::FeedSample);
        if !availability.is_available() {
            return Err(AppError::Gated {
                capability: Capability::FeedSample,
                availability,
            });
        }
        self.source.load()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiktok_core::DefaultCapabilityMap;
    use tiktok_web::Fetch;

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
        let url: tiktok_web::Url = "https://www.tiktok.com/foryou".parse().expect("url");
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
        let body = page_body(Fetch::Page {
            url,
            status: 200,
            body: "<html></html>".to_owned(),
        })
        .expect("page");
        assert_eq!(body, "<html></html>");
    }
}

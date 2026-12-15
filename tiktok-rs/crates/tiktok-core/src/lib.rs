//! Domain types, the capability model, and policy errors.
//!
//! This crate has no I/O, no async runtime, and no secret types. The capability
//! model is compiled in: a gated capability is a value, never a retry hint.
//!
//! Evidence ids (`E01`, `B2`, ...) refer to `../../research/README.md` and
//! `../../research/ACCESS_CONTROL_AND_LIMITATIONS.md`.

#![forbid(unsafe_code)]

use core::fmt;

/// Everything the client can attempt, including the surfaces it refuses.
///
/// Adding a variant is cheap; making one `Available` without evidence is the
/// architectural change that requires a new ADR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Capability {
    FeedSample,
    FeedPagination,
    FollowingFeed,
    SearchResults,
    SearchSuggestions,
    ProfileMetadata,
    ProfileGrid,
    ItemDetail,
    Comments,
    Replies,
    Captions,
    Playback,
    OEmbed,
    Navigation,
    AnonymousSession,
    SignedInSession,
    Like,
    Follow,
    CommentPublish,
    ShareLink,
    ShareDm,
    Notifications,
    Dm,
    Live,
    Drm,
    // V2.1 (ADR-0015). Present in every build so the UI can explain them.
    WebViewLogin,
    AccountSwitch,
    SessionPersistence,
}

impl Capability {
    /// Every capability, in a stable UI order.
    pub const ALL: [Capability; 28] = [
        Capability::FeedSample,
        Capability::FeedPagination,
        Capability::FollowingFeed,
        Capability::SearchResults,
        Capability::SearchSuggestions,
        Capability::ProfileMetadata,
        Capability::ProfileGrid,
        Capability::ItemDetail,
        Capability::Comments,
        Capability::Replies,
        Capability::Captions,
        Capability::Playback,
        Capability::OEmbed,
        Capability::Navigation,
        Capability::AnonymousSession,
        Capability::SignedInSession,
        Capability::Like,
        Capability::Follow,
        Capability::CommentPublish,
        Capability::ShareLink,
        Capability::ShareDm,
        Capability::Notifications,
        Capability::Dm,
        Capability::Live,
        Capability::Drm,
        Capability::WebViewLogin,
        Capability::AccountSwitch,
        Capability::SessionPersistence,
    ];

    /// A short, human-readable name. Not localized; the UI supplies copy.
    pub const fn label(self) -> &'static str {
        match self {
            Capability::FeedSample => "For You (anonymous sample)",
            Capability::FeedPagination => "For You (pagination)",
            Capability::FollowingFeed => "Following feed",
            Capability::SearchResults => "Search results",
            Capability::SearchSuggestions => "Search suggestions",
            Capability::ProfileMetadata => "Profile header",
            Capability::ProfileGrid => "Profile video grid",
            Capability::ItemDetail => "Video detail JSON",
            Capability::Comments => "Comments",
            Capability::Replies => "Comment replies",
            Capability::Captions => "Captions / subtitles",
            Capability::Playback => "Native playback",
            Capability::OEmbed => "oEmbed metadata",
            Capability::Navigation => "In-app navigation",
            Capability::AnonymousSession => "Anonymous identity",
            Capability::SignedInSession => "Signed-in session",
            Capability::Like => "Like",
            Capability::Follow => "Follow",
            Capability::CommentPublish => "Post a comment",
            Capability::ShareLink => "Share link",
            Capability::ShareDm => "Share to direct message",
            Capability::Notifications => "Notifications",
            Capability::Dm => "Direct messages",
            Capability::Live => "LIVE",
            Capability::Drm => "DRM / premium video",
            Capability::WebViewLogin => "Sign in (isolated window)",
            Capability::AccountSwitch => "Switch account",
            Capability::SessionPersistence => "Keep session across restarts",
        }
    }

    /// True for surfaces that require request attestation or a session today.
    /// Used only by tests and the CLI's summary line.
    pub const fn is_gated(self) -> bool {
        matches!(
            self,
            Capability::FeedPagination
                | Capability::FollowingFeed
                | Capability::SearchResults
                | Capability::ProfileGrid
                | Capability::ItemDetail
                | Capability::Like
                | Capability::Follow
                | Capability::CommentPublish
                | Capability::ShareDm
                | Capability::Notifications
                | Capability::Dm
                | Capability::Live
        )
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A documented barrier from `ACCESS_CONTROL_AND_LIMITATIONS.md`.
///
/// The barrier is evidence, not an instruction. There is deliberately no
/// "solve" method and no variant for a signing layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Barrier {
    /// B1 — edge WAF JavaScript challenge.
    WafChallenge,
    /// B2 — request attestation (`webmssdk` / signed parameters).
    Attestation,
    /// B3 — CAPTCHA.
    Captcha,
    /// B4 — authentication required.
    Authentication,
    /// B5 — rate / frequency control.
    RateControl,
    /// B6 — DRM licence.
    Drm,
    /// B7 — geo / age restriction.
    GeoAge,
}

impl Barrier {
    pub const fn id(self) -> &'static str {
        match self {
            Barrier::WafChallenge => "B1",
            Barrier::Attestation => "B2",
            Barrier::Captcha => "B3",
            Barrier::Authentication => "B4",
            Barrier::RateControl => "B5",
            Barrier::Drm => "B6",
            Barrier::GeoAge => "B7",
        }
    }

    pub const fn explain(self) -> &'static str {
        match self {
            Barrier::WafChallenge => {
                "TikTok's edge returned a JavaScript challenge instead of the page."
            }
            Barrier::Attestation => {
                "TikTok requires a signed request that this client does not produce."
            }
            Barrier::Captcha => "A CAPTCHA must be completed by a person in a browser.",
            Barrier::Authentication => "This surface needs a signed-in TikTok session.",
            Barrier::RateControl => "TikTok is limiting request frequency for this address.",
            Barrier::Drm => "This content is DRM-protected and is refused by policy.",
            Barrier::GeoAge => "This content is restricted by region or age.",
        }
    }
}

/// What the client may claim about a capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// Works, but with a documented bound (for example "2-item sample").
    Limited(&'static str),
    /// Technically possible, blocked by an access-control mechanism.
    AccessControlled(Barrier),
    /// Not yet observed; the client must say so rather than guess.
    Unverified(&'static str),
    /// Refused by policy or impossible by design (DRM, credential forms).
    Unavailable(&'static str),
}

impl Availability {
    pub const fn is_available(self) -> bool {
        matches!(self, Availability::Available | Availability::Limited(_))
    }
}

/// A compiled-in capability map. Tests construct it; the binary prints it.
pub trait CapabilityMap {
    fn availability(&self, capability: Capability) -> Availability;
}

/// The default (anonymous) map from the V2 evidence.
///
/// Values are not tunable at runtime. A debug override may exist for tests but
/// is never shipped.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultCapabilityMap;

impl CapabilityMap for DefaultCapabilityMap {
    fn availability(&self, capability: Capability) -> Availability {
        use Availability::*;
        use Barrier::*;
        use Capability::*;
        match capability {
            FeedSample => Limited("anonymous SSR sample, typically 2 items"),
            FeedPagination => AccessControlled(Attestation),
            FollowingFeed => AccessControlled(Authentication),
            SearchResults => AccessControlled(Attestation),
            SearchSuggestions => Limited("the keyword is ignored by the edge"),
            ProfileMetadata => AccessControlled(RateControl),
            ProfileGrid => AccessControlled(Attestation),
            ItemDetail => AccessControlled(Attestation),
            Comments => Available,
            Replies => Available,
            Captions => Unverified("subtitle tracks were not observed in the sample"),
            Playback => Limited("progressive MP4; some items may be unavailable"),
            OEmbed => Available,
            Navigation => Available,
            AnonymousSession => Available,
            SignedInSession => AccessControlled(Authentication),
            Like => AccessControlled(Authentication),
            Follow => AccessControlled(Authentication),
            CommentPublish => AccessControlled(Authentication),
            ShareLink => Available,
            ShareDm => AccessControlled(Authentication),
            Notifications => AccessControlled(Authentication),
            Dm => AccessControlled(Authentication),
            Live => AccessControlled(Attestation),
            Capability::Drm => Unavailable("DRM is refused by policy"),
            WebViewLogin => Unavailable("authenticated build only (ADR-0015)"),
            AccountSwitch => Unavailable("authenticated build only (ADR-0016)"),
            SessionPersistence => Unavailable("anonymous build keeps only ttwid"),
        }
    }
}

/// Map used by the `auth-webview` build: signing in is possible, gated
/// surfaces are still gated. Compile-time selected in the binary.
#[derive(Clone, Copy, Debug, Default)]
pub struct AuthCapabilityMap;

impl CapabilityMap for AuthCapabilityMap {
    fn availability(&self, capability: Capability) -> Availability {
        use Availability::*;
        use Capability::*;
        match capability {
            WebViewLogin => Limited("isolated window; not every method is supported"),
            AccountSwitch => Limited("up to five isolated accounts"),
            SessionPersistence => Limited("OS keyring; session-only mode when unavailable"),
            SignedInSession => Limited("signed in (limited verification)"),
            other => DefaultCapabilityMap.availability(other),
        }
    }
}

/// The runtime expression of the capability matrix.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PolicyError {
    #[error("capability not available: {0}")]
    UnsupportedCapability(Capability),
    #[error("operation refused by policy: {0}")]
    Refused(&'static str),
}

/// Look up a capability and turn a non-available result into a `PolicyError`.
pub fn require(map: &dyn CapabilityMap, capability: Capability) -> Result<(), PolicyError> {
    let availability = map.availability(capability);
    if availability.is_available() {
        Ok(())
    } else {
        Err(PolicyError::UnsupportedCapability(capability))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Map(DefaultCapabilityMap);

    impl Map {
        fn a(&self, c: Capability) -> Availability {
            self.0.availability(c)
        }
    }

    #[test]
    fn gated_capabilities_stay_gated() {
        let m = Map(DefaultCapabilityMap);
        for c in [
            Capability::FeedPagination,
            Capability::SearchResults,
            Capability::ProfileGrid,
            Capability::ItemDetail,
            Capability::Like,
            Capability::Follow,
            Capability::CommentPublish,
            Capability::Notifications,
            Capability::Dm,
            Capability::Live,
        ] {
            assert!(
                matches!(m.a(c), Availability::AccessControlled(_)),
                "{c:?} must be AccessControlled, got {:?}",
                m.a(c)
            );
        }
    }

    #[test]
    fn observed_reads_are_not_marked_unavailable() {
        let m = DefaultCapabilityMap;
        for c in [
            Capability::FeedSample,
            Capability::Comments,
            Capability::Replies,
            Capability::OEmbed,
            Capability::Playback,
            Capability::Navigation,
            Capability::AnonymousSession,
        ] {
            assert!(m.availability(c).is_available(), "{c:?}");
        }
    }

    #[test]
    fn signing_in_does_not_unlock_attestation_gated_rows() {
        let auth = AuthCapabilityMap;
        assert!(
            auth.availability(Capability::SignedInSession)
                .is_available()
        );
        for c in [
            Capability::FeedPagination,
            Capability::SearchResults,
            Capability::Like,
            Capability::Follow,
            Capability::CommentPublish,
            Capability::Notifications,
            Capability::Dm,
        ] {
            assert!(
                matches!(auth.availability(c), Availability::AccessControlled(_)),
                "auth map must not unlock {c:?}"
            );
        }
    }

    #[test]
    fn auth_capabilities_are_absent_from_the_default_map() {
        let m = DefaultCapabilityMap;
        for c in [
            Capability::WebViewLogin,
            Capability::AccountSwitch,
            Capability::SessionPersistence,
        ] {
            assert!(matches!(m.availability(c), Availability::Unavailable(_)));
        }
    }

    #[test]
    fn require_reports_the_blocking_capability() {
        let err = require(&DefaultCapabilityMap, Capability::Like).unwrap_err();
        assert_eq!(err, PolicyError::UnsupportedCapability(Capability::Like));
        assert!(require(&DefaultCapabilityMap, Capability::Comments).is_ok());
    }

    #[test]
    fn every_capability_has_a_label_and_is_listed_once() {
        let mut seen = std::collections::BTreeSet::new();
        for c in Capability::ALL {
            assert!(!c.label().is_empty());
            assert!(seen.insert(c), "duplicate in Capability::ALL: {c:?}");
        }
        assert_eq!(seen.len(), Capability::ALL.len());
    }

    #[test]
    fn barrier_ids_are_the_documented_ones() {
        assert_eq!(Barrier::WafChallenge.id(), "B1");
        assert_eq!(Barrier::Attestation.id(), "B2");
        assert_eq!(Barrier::Captcha.id(), "B3");
        assert_eq!(Barrier::Authentication.id(), "B4");
        assert_eq!(Barrier::RateControl.id(), "B5");
        assert_eq!(Barrier::Drm.id(), "B6");
        assert_eq!(Barrier::GeoAge.id(), "B7");
    }
}

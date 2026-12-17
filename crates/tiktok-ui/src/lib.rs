//! Routes, navigation, the design system and the application shell.
//!
//! Two rules survived Phase 0 and shape Phase 1:
//!
//! 1. **Every surface asks the capability map before it draws an enabled
//!    control.** A gated capability is a visible, disabled state with a reason,
//!    never a spinner and never a button that fails after the click.
//! 2. **The UI owns no I/O.** Feed cards are view models; the binary maps
//!    parsed fixture items into them.
//!
//! The shell is intentionally built on egui only. eframe lives in the binary so
//! this crate stays testable with a headless [`egui::Context`].

#![forbid(unsafe_code)]

pub mod color;
pub mod gallery;
pub mod glass;
pub mod i18n;
pub mod pager;
pub mod poster;
pub mod shell;
pub mod theme;
pub mod tokens;
pub mod widgets;

pub use i18n::Language;
pub use shell::{
    CacheStatusUi, CommentThread, CommentView, Environment, FeedCard, LibraryIntent,
    LibraryItemView, NavMode, PlaybackAudioUi, PlaybackSourceUi, PlaybackUiSnapshot, ProfileView,
    Shell, SocialIntent, SuggestionView, UploadIntent, VideoFrameData,
};
pub use theme::{Theme, install_fonts};
pub use tokens::ThemeMode;

use tiktok_core::{Availability, Barrier, Capability, CapabilityMap};

/// A top-level surface. The profile and item routes carry an id so the shell
/// can preserve navigation without a second lookup.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Route {
    ForYou,
    Explore,
    Following,
    Profile(String),
    Item(String),
    Search(String),
    Gallery,
    Saved,
    Settings,
    Upload,
    NotFound,
}

impl Route {
    /// Parse an in-app path. Unknown paths become `NotFound`, never a panic.
    pub fn parse(path: &str) -> Self {
        let path = path.trim();
        let path = path.strip_prefix('/').unwrap_or(path);
        let path = path.split(['?', '#']).next().unwrap_or(path);
        let mut parts = path.split('/').filter(|part| !part.is_empty());
        match (parts.next(), parts.next(), parts.next()) {
            (None, None, None) => Route::ForYou,
            (Some("foryou"), None, None) => Route::ForYou,
            (Some("explore"), None, None) => Route::Explore,
            (Some("following"), None, None) => Route::Following,
            (Some("gallery"), None, None) => Route::Gallery,
            (Some("saved"), None, None) => Route::Saved,
            (Some("settings"), None, None) => Route::Settings,
            (Some("upload"), None, None) => Route::Upload,
            (Some("search"), Some(query), None) => Route::Search(query.to_owned()),
            (Some("item"), Some(id), None) => Route::Item(id.to_owned()),
            (Some("profile"), Some(handle), None) => Route::Profile(handle.to_owned()),
            _ => Route::NotFound,
        }
    }

    /// The canonical path for this route.
    pub fn path(&self) -> String {
        match self {
            Route::ForYou => "/foryou".to_owned(),
            Route::Explore => "/explore".to_owned(),
            Route::Following => "/following".to_owned(),
            Route::Gallery => "/gallery".to_owned(),
            Route::Saved => "/saved".to_owned(),
            Route::Settings => "/settings".to_owned(),
            Route::Upload => "/upload".to_owned(),
            Route::Search(query) => format!("/search/{query}"),
            Route::Item(id) => format!("/item/{id}"),
            Route::Profile(handle) => format!("/profile/{handle}"),
            Route::NotFound => "/404".to_owned(),
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            Route::ForYou => "For You",
            Route::Explore => "Explore",
            Route::Following => "Following",
            Route::Profile(_) => "Profile",
            Route::Item(_) => "Video",
            Route::Search(_) => "Search",
            Route::Gallery => "Gallery",
            Route::Saved => "Saved",
            Route::Settings => "Settings",
            Route::Upload => "Upload",
            Route::NotFound => "Not found",
        }
    }

    /// Whether two routes belong to the same nav section, ignoring payloads.
    pub fn same_section(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// What a control renders for a capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityState {
    /// The feature works.
    Available,
    /// It works, with a visible bound (the copy says what the bound is).
    Sample(&'static str),
    /// Disabled, with the documented barrier as the tooltip.
    Gated(Barrier),
    /// Enabled but labelled "unverified" (the client must not overclaim).
    Unverified(&'static str),
    /// Not drawn as an action at all (DRM, credential forms).
    Unavailable(&'static str),
    /// Nothing is here, and that is not a failure (no comments yet).
    Empty(&'static str),
}

impl CapabilityState {
    /// Only states that represent a working surface are clickable.
    pub fn is_enabled(self) -> bool {
        matches!(
            self,
            CapabilityState::Available | CapabilityState::Sample(_)
        )
    }

    /// Short status tag for the table and the tooltip. Stable, not localized.
    pub fn tag(self) -> &'static str {
        match self {
            CapabilityState::Available => "available",
            CapabilityState::Sample(_) => "sample",
            CapabilityState::Gated(_) => "gated",
            CapabilityState::Unverified(_) => "unverified",
            CapabilityState::Unavailable(_) => "unavailable",
            CapabilityState::Empty(_) => "empty",
        }
    }

    /// Why the control is disabled, or what the bound is.
    pub fn reason(self) -> &'static str {
        match self {
            CapabilityState::Available => "works",
            CapabilityState::Sample(note)
            | CapabilityState::Unverified(note)
            | CapabilityState::Unavailable(note)
            | CapabilityState::Empty(note) => note,
            CapabilityState::Gated(barrier) => barrier.explain(),
        }
    }

    /// Documented barrier id (`B1`..`B7`) for a gated state, if any.
    pub fn code(self) -> Option<&'static str> {
        match self {
            CapabilityState::Gated(barrier) => Some(barrier.id()),
            _ => None,
        }
    }
}

/// Project the compiled-in map into the state the shell renders.
pub fn state_for(map: &dyn CapabilityMap, capability: Capability) -> CapabilityState {
    match map.availability(capability) {
        Availability::Available => CapabilityState::Available,
        Availability::Limited(note) => CapabilityState::Sample(note),
        Availability::AccessControlled(barrier) => CapabilityState::Gated(barrier),
        Availability::Unverified(note) => CapabilityState::Unverified(note),
        Availability::Unavailable(note) => CapabilityState::Unavailable(note),
    }
}

/// Whether an action may be dispatched. The shell calls this immediately before
/// creating the callback, so a disabled control has no code path at all.
pub fn action_enabled(map: &dyn CapabilityMap, capability: Capability) -> bool {
    state_for(map, capability).is_enabled()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiktok_core::{AuthCapabilityMap, DefaultCapabilityMap};

    #[test]
    fn routes_round_trip_and_reject_unknown_shapes() {
        for route in [
            Route::ForYou,
            Route::Explore,
            Route::Following,
            Route::Gallery,
            Route::Saved,
            Route::Settings,
            Route::Upload,
            Route::Search("cat videos".to_owned()),
            Route::Item("7697248772358769938".to_owned()),
            Route::Profile("somehandle".to_owned()),
        ] {
            assert_eq!(Route::parse(&route.path()), route);
            assert!(!route.title().is_empty());
        }
        assert_eq!(Route::parse("/"), Route::ForYou);
        assert_eq!(Route::parse(""), Route::ForYou);
        assert_eq!(Route::parse("/foryou?lang=en"), Route::ForYou);
        assert_eq!(Route::parse("/wat"), Route::NotFound);
        assert_eq!(Route::parse("/profile/a/b"), Route::NotFound);
    }

    #[test]
    fn gated_capabilities_are_disabled_with_a_barrier_reason() {
        let map = DefaultCapabilityMap;
        let state = state_for(&map, Capability::SearchResults);
        assert_eq!(state, CapabilityState::Gated(Barrier::Attestation));
        assert!(!state.is_enabled());
        assert_eq!(state.tag(), "gated");
        assert_eq!(state.code(), Some("B2"));
        assert!(state.reason().contains("signed request"));
        assert!(!action_enabled(&map, Capability::SearchResults));
        assert!(!action_enabled(&map, Capability::ItemDetail));
        assert!(action_enabled(&map, Capability::FeedSample));
    }

    #[test]
    fn feed_pagination_is_unlocked_with_the_quickjs_signer() {
        let map = DefaultCapabilityMap;
        let state = state_for(&map, Capability::FeedPagination);
        assert_eq!(state, CapabilityState::Available);
        assert!(state.is_enabled());
        assert_eq!(state.tag(), "available");
        assert_eq!(state.code(), None);
        assert!(action_enabled(&map, Capability::FeedPagination));
    }

    #[test]
    fn authenticated_surfaces_are_unlocked_in_phase_8() {
        let map = DefaultCapabilityMap;
        for capability in [
            Capability::FollowingFeed,
            Capability::ProfileMetadata,
            Capability::ProfileGrid,
            Capability::SignedInSession,
            Capability::Like,
            Capability::Follow,
            Capability::CommentPublish,
            Capability::ShareLink,
            Capability::WebViewLogin,
            Capability::SessionPersistence,
        ] {
            assert!(
                action_enabled(&map, capability),
                "{capability:?} must be enabled in Phase 8"
            );
        }
        assert_eq!(state_for(&map, Capability::WebViewLogin).tag(), "available");
        assert_eq!(
            state_for(&map, Capability::Drm),
            CapabilityState::Unavailable("DRM is refused by policy")
        );
        assert!(matches!(
            state_for(&map, Capability::SearchResults),
            CapabilityState::Gated(_)
        ));
        assert!(matches!(
            state_for(&map, Capability::ItemDetail),
            CapabilityState::Gated(_)
        ));
    }

    #[test]
    fn the_auth_map_alias_matches_the_default_capability_table() {
        let map = AuthCapabilityMap;
        let default = DefaultCapabilityMap;
        assert_eq!(
            state_for(&map, Capability::WebViewLogin),
            state_for(&default, Capability::WebViewLogin)
        );
        assert_eq!(
            state_for(&map, Capability::FollowingFeed),
            CapabilityState::Available
        );
        assert_eq!(
            state_for(&map, Capability::Like),
            CapabilityState::Available
        );
        assert!(matches!(
            state_for(&map, Capability::SearchResults),
            CapabilityState::Gated(_)
        ));
        assert_eq!(
            state_for(&map, Capability::FeedPagination),
            CapabilityState::Available
        );
    }

    #[test]
    fn sample_and_unverified_states_keep_their_copy() {
        let map = DefaultCapabilityMap;
        assert_eq!(
            state_for(&map, Capability::FeedSample),
            CapabilityState::Sample("anonymous SSR sample, typically 2 items")
        );
        assert_eq!(state_for(&map, Capability::Captions).tag(), "unverified");
    }

    #[test]
    fn empty_is_not_gated_and_not_an_error() {
        let state = CapabilityState::Empty("No comments yet.");
        assert!(!state.is_enabled());
        assert_eq!(state.tag(), "empty");
        assert_eq!(state.reason(), "No comments yet.");
        assert_eq!(state.code(), None);
    }

    #[test]
    fn same_section_ignores_payloads() {
        assert!(Route::Profile("a".to_owned()).same_section(&Route::Profile("b".to_owned())));
        assert!(!Route::Profile("a".to_owned()).same_section(&Route::Item("a".to_owned())));
    }
}

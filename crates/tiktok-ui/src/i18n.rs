//! Bilingual UI copy.
//!
//! Vietnamese is the default; English is one switch away. Every string the
//! shell draws goes through [`Language::pick`] or a typed helper, so changing
//! language is a single field on the shell rather than a global side effect.
//!
//! Technical identifiers stay verbatim: the `Anonymous` / `AccessControlled`
//! badges, route paths, barrier codes (`B1`..`B7`) and token names. They are
//! product/status vocabulary, not prose.

use tiktok_core::Barrier;

use crate::Route;

/// The language of the interface copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    /// Tiếng Việt (default).
    #[default]
    Vi,
    /// English.
    En,
}

impl Language {
    /// Stable id used by the CLI and the environment variable.
    pub fn label(self) -> &'static str {
        match self {
            Self::Vi => "vi",
            Self::En => "en",
        }
    }

    /// The name shown in the language switch.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Vi => "Tiếng Việt",
            Self::En => "English",
        }
    }

    /// Parse `vi`, `vi-VN`, `en`, `en_US`, and the common aliases.
    pub fn parse(value: &str) -> Option<Self> {
        let base = value
            .trim()
            .to_ascii_lowercase()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_owned();
        match base.as_str() {
            "vi" | "vie" | "vn" => Some(Self::Vi),
            "en" | "eng" => Some(Self::En),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Vi => Self::En,
            Self::En => Self::Vi,
        }
    }

    /// Pick the Vietnamese or English copy. The pair is always written together
    /// at the call site, so no key can go missing from one language.
    pub fn pick(self, vi: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::Vi => vi,
            Self::En => en,
        }
    }

    pub fn route_title(self, route: &Route) -> &'static str {
        match route {
            Route::ForYou => self.pick("Dành cho bạn", "For You"),
            Route::Explore => self.pick("Khám phá", "Explore"),
            Route::Following => self.pick("Đang theo dõi", "Following"),
            Route::Profile(_) => self.pick("Hồ sơ", "Profile"),
            Route::Item(_) => self.pick("Video", "Video"),
            Route::Search(_) => self.pick("Tìm kiếm", "Search"),
            Route::Gallery => self.pick("Thư viện token", "Gallery"),
            Route::Saved => self.pick("Đã lưu / Lịch sử", "Saved / History"),
            Route::Settings => self.pick("Cài đặt", "Settings"),
            Route::Upload => self.pick("Đăng video", "Upload video"),
            Route::NotFound => self.pick("Không tìm thấy", "Not found"),
        }
    }

    /// Localized explanation of an access-control barrier.
    pub fn barrier(self, barrier: Barrier) -> &'static str {
        match self {
            Self::Vi => match barrier {
                Barrier::WafChallenge => {
                    "Edge của TikTok trả về thử thách JavaScript thay vì trang."
                }
                Barrier::Attestation => {
                    "TikTok yêu cầu request có chữ ký mà client này không tạo ra cho bề mặt này."
                }
                Barrier::Captcha => "CAPTCHA phải do người thật hoàn thành trong trình duyệt.",
                Barrier::Authentication => "Bề mặt này cần phiên TikTok đã đăng nhập.",
                Barrier::RateControl => "TikTok đang giới hạn tần suất request cho địa chỉ này.",
                Barrier::Drm => "Nội dung này có DRM và bị từ chối theo chính sách.",
                Barrier::GeoAge => "Nội dung này bị giới hạn theo vùng hoặc độ tuổi.",
            },
            Self::En => barrier.explain(),
        }
    }

    /// Translate the fixed capability notes compiled into `tiktok-core`.
    pub fn note(self, note: &'static str) -> &'static str {
        if self == Self::En {
            return note;
        }
        match note {
            "anonymous SSR sample, typically 2 items" => "mẫu SSR ẩn danh, thường 2 mục",
            "the keyword is ignored by the edge" => "edge bỏ qua từ khoá",
            "subtitle tracks were not observed in the sample" => {
                "không thấy track phụ đề trong mẫu"
            }
            "progressive MP4; some items may be unavailable" => {
                "MP4 progressive; một số mục có thể không khả dụng"
            }
            "isolated window; not every method is supported" => {
                "cửa sổ cô lập; không phải phương thức nào cũng được hỗ trợ"
            }
            "up to five isolated accounts" => "tối đa năm tài khoản cô lập",
            "OS keyring; session-only mode when unavailable" => {
                "keyring của hệ điều hành; chế độ chỉ phiên khi không khả dụng"
            }
            "signed in (limited verification)" => "đã đăng nhập (xác minh hạn chế)",
            "DRM is refused by policy" => "DRM bị từ chối theo chính sách",
            "authenticated build only (ADR-0015)" => "chỉ bản đã xác thực (ADR-0015)",
            "authenticated build only (ADR-0016)" => "chỉ bản đã xác thực (ADR-0016)",
            "anonymous build keeps only ttwid" => "bản ẩn danh chỉ giữ ttwid",
            _ => note,
        }
    }

    /// Localized short tag for a capability state.
    pub fn state_tag(self, tag: &'static str) -> &'static str {
        if self == Self::En {
            return tag;
        }
        match tag {
            "available" => "khả dụng",
            "sample" => "mẫu",
            "gated" => "bị chặn",
            "unverified" => "chưa xác minh",
            "unavailable" => "không hỗ trợ",
            "empty" => "trống",
            _ => tag,
        }
    }

    /// Localized reason for a capability state.
    pub fn state_reason(self, state: crate::CapabilityState) -> &'static str {
        use crate::CapabilityState;
        match state {
            CapabilityState::Available => self.pick("hoạt động", "works"),
            CapabilityState::Gated(barrier) => self.barrier(barrier),
            CapabilityState::Sample(note)
            | CapabilityState::Unverified(note)
            | CapabilityState::Unavailable(note)
            | CapabilityState::Empty(note) => self.note(note),
        }
    }

    pub fn motion(self, reduced: bool) -> &'static str {
        match (self, reduced) {
            (Self::Vi, true) => "chuyển động: tắt",
            (Self::Vi, false) => "chuyển động: bật",
            (Self::En, true) => "motion: off",
            (Self::En, false) => "motion: on",
        }
    }

    pub fn theme_name(self, dark: bool) -> &'static str {
        match (self, dark) {
            (Self::Vi, true) => "tối",
            (Self::Vi, false) => "sáng",
            (Self::En, true) => "dark",
            (Self::En, false) => "light",
        }
    }

    pub fn follow(self, enabled: bool) -> &'static str {
        match (self, enabled) {
            (Self::Vi, true) => "Theo dõi",
            (Self::Vi, false) => "Theo dõi bị chặn",
            (Self::En, true) => "Follow",
            (Self::En, false) => "Follow gated",
        }
    }

    pub fn items(self, count: usize) -> String {
        match self {
            Self::Vi => format!("{count} mục"),
            Self::En => format!("{count} items"),
        }
    }

    pub fn glass_status(self, used: usize, max: usize, fallbacks: usize) -> String {
        match self {
            Self::Vi => format!("kính {used}/{max} (+{fallbacks} đặc)"),
            Self::En => format!("glass {used}/{max} (+{fallbacks} solid)"),
        }
    }

    pub fn snap_measured(self, measured: f32, target: f32) -> String {
        match self {
            Self::Vi => format!("snap feed đo được {measured:.0} ms (mục tiêu {target:.0} ms)"),
            Self::En => {
                format!("feed snap measured {measured:.0} ms (target {target:.0} ms)")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_locale_tags_and_defaults_to_vietnamese() {
        assert_eq!(Language::default(), Language::Vi);
        assert_eq!(Language::parse("vi"), Some(Language::Vi));
        assert_eq!(Language::parse("vi-VN"), Some(Language::Vi));
        assert_eq!(Language::parse("EN_us"), Some(Language::En));
        assert_eq!(Language::parse("fr"), None);
        assert_eq!(Language::Vi.next(), Language::En);
        assert_eq!(Language::En.next(), Language::Vi);
    }

    #[test]
    fn every_barrier_has_copy_in_both_languages() {
        for barrier in [
            Barrier::WafChallenge,
            Barrier::Attestation,
            Barrier::Captcha,
            Barrier::Authentication,
            Barrier::RateControl,
            Barrier::Drm,
            Barrier::GeoAge,
        ] {
            for language in [Language::Vi, Language::En] {
                assert!(!language.barrier(barrier).is_empty());
            }
            assert_ne!(Language::Vi.barrier(barrier), Language::En.barrier(barrier));
        }
    }

    #[test]
    fn route_titles_are_language_specific() {
        for route in [Route::ForYou, Route::Gallery, Route::NotFound] {
            assert!(!Language::Vi.route_title(&route).is_empty());
            assert_ne!(
                Language::Vi.route_title(&route),
                Language::En.route_title(&route)
            );
        }
    }

    #[test]
    fn state_tags_and_notes_are_translated() {
        assert_eq!(Language::Vi.state_tag("gated"), "bị chặn");
        assert_eq!(Language::En.state_tag("gated"), "gated");
        assert_eq!(
            Language::Vi.note("DRM is refused by policy"),
            "DRM bị từ chối theo chính sách"
        );
        assert_eq!(
            Language::En.note("DRM is refused by policy"),
            "DRM is refused by policy"
        );
    }
}

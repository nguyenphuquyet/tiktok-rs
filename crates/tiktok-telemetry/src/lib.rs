//! Tracing setup and redaction.
//!
//! Two values never reach a log, a crash report or a metric: a cookie value and
//! a signed query parameter. The redactors here are pure functions so they can
//! be tested without a subscriber.

#![forbid(unsafe_code)]

use std::fmt::Write as _;

pub use tracing::Level;

/// Query keys whose values must never be logged. Membership is by lowercase
/// name; the list is intentionally broader than the identity cookie allow-list
/// because a telemetry line is a different threat surface.
pub const SENSITIVE_QUERY_KEYS: &[&str] = &[
    "x-bogus",
    "x-gnarly",
    "mstoken",
    "ms_token",
    "sessionid",
    "sessionid_ss",
    "sid_tt",
    "sid_guard",
    "sid_ucp_v1",
    "ssid_ucp_v1",
    "uid_tt",
    "uid_tt_ss",
    "tt_csrf_token",
    "passport_csrf_token",
    "ttwid",
    "tt_chain_token",
    "odin_tt",
    "cmpl_token",
    "token",
    "access_token",
    "refresh_token",
    "id_token",
    "code",
    "state",
    "_abck",
    "bm_sz",
    "bm_sv",
    "ak_bmsc",
    "s_v_web_id",
];

/// Query keys whose values are safe to keep. Everything else is redacted, so a
/// newly observed parameter is private by default.
pub const SAFE_QUERY_KEYS: &[&str] = &["lang", "region", "app", "appid", "idc", "page", "cursor"];

/// The redaction marker. It carries no length and no prefix of the value.
pub const REDACTED: &str = "<redacted>";

/// Install the global subscriber. Returns whether this call installed it.
///
/// A second call is a no-op; the binary calls this once.
pub fn init(level: tracing::Level) -> bool {
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_target(false)
        .with_ansi(false)
        .without_time()
        .try_init()
        .is_ok()
}

/// Redact every value in a `Cookie` header, preserving only names.
pub fn redact_cookie_header(header: &str) -> String {
    let mut output = String::new();
    for pair in header.split(';') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        if !output.is_empty() {
            output.push_str("; ");
        }
        match pair.split_once('=') {
            Some((name, _value)) => {
                let _ = write!(output, "{name}={REDACTED}");
            }
            None => output.push_str(REDACTED),
        }
    }
    output
}

/// Redact a URL's query string. The scheme, host and path are kept so a log line
/// still says which route failed.
pub fn redact_url(input: &str) -> String {
    let base = match input.split_once('#') {
        Some((base, _fragment)) => base,
        None => input,
    };
    let Some((path, query)) = base.split_once('?') else {
        return input.to_owned();
    };

    let mut output = String::with_capacity(path.len() + query.len() + 16);
    output.push_str(path);
    output.push('?');
    for (index, pair) in query.split('&').enumerate() {
        if index > 0 {
            output.push('&');
        }
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let lower = key.to_ascii_lowercase();
        if SAFE_QUERY_KEYS.contains(&lower.as_str()) {
            let _ = write!(output, "{key}={value}");
        } else if SENSITIVE_QUERY_KEYS.contains(&lower.as_str()) || !value.is_empty() {
            let _ = write!(output, "{key}={REDACTED}");
        } else {
            output.push_str(key);
        }
    }
    output
}

/// True when a query parameter must be redacted.
pub fn is_sensitive_query_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    SENSITIVE_QUERY_KEYS.contains(&lower.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_values_never_survive_redaction() {
        let header = "ttwid=abc123; sessionid=def456; tt_csrf_token=ghi789";
        let redacted = redact_cookie_header(header);
        assert_eq!(
            redacted,
            "ttwid=<redacted>; sessionid=<redacted>; tt_csrf_token=<redacted>"
        );
        for secret in ["abc123", "def456", "ghi789"] {
            assert!(!redacted.contains(secret));
        }
    }

    #[test]
    fn a_valueless_cookie_pair_is_not_echoed() {
        let redacted = redact_cookie_header("broken; ttwid=abc");
        assert_eq!(redacted, "<redacted>; ttwid=<redacted>");
        assert!(!redacted.contains("broken"));
    }

    #[test]
    fn signed_query_values_are_redacted_but_routes_stay_readable() {
        let url = "https://www.tiktok.com/foryou?lang=en&msToken=secretvalue&x-signature=abcdef";
        let redacted = redact_url(url);
        assert!(redacted.starts_with("https://www.tiktok.com/foryou?"));
        assert!(redacted.contains("lang=en"));
        assert!(redacted.contains("msToken=<redacted>"));
        assert!(redacted.contains("x-signature=<redacted>"));
        assert!(!redacted.contains("secretvalue"));
        assert!(!redacted.contains("abcdef"));
    }

    #[test]
    fn unknown_parameters_are_redacted_by_default() {
        let redacted = redact_url("https://example.invalid/x?brand_new_param=value&page=2");
        assert!(redacted.contains("brand_new_param=<redacted>"));
        assert!(redacted.contains("page=2"));
        assert!(!redacted.contains("value"));
    }

    #[test]
    fn a_url_without_a_query_is_unchanged() {
        let url = "https://www.tiktok.com/@someone/video/123";
        assert_eq!(redact_url(url), url);
        assert_eq!(
            redact_url("https://www.tiktok.com/foryou#top"),
            "https://www.tiktok.com/foryou#top"
        );
    }

    #[test]
    fn the_sensitive_list_covers_the_attestation_boundary() {
        for key in [
            "msToken",
            "X-Bogus",
            "X-Gnarly",
            "_abck",
            "bm_sz",
            "s_v_web_id",
            "sessionid",
        ] {
            assert!(is_sensitive_query_key(key), "{key}");
        }
        assert!(!is_sensitive_query_key("lang"));
    }
}

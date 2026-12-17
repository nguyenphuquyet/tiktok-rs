#!/bin/sh
# Guard for the approved QuickJS attestation architecture.
#
# The For You pagination route is allowed to execute TikTok's public
# `webmssdk.js` inside embedded QuickJS and to read/merge the cookies that the
# public page itself issues (see ADR-0011 and `tiktok-web::signing`). Bypass
# mechanisms (CAPTCHA solving, WAF/rate-limit bypass, browser automation, cookie
# jars, wrapper shells) and credential storage remain prohibited. Runs offline
# in Linux CI and Git Bash; exits non-zero on any hit.

set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

fail=0
err() {
    printf 'NO-BYPASS FAIL: %s\n' "$*" >&2
    fail=1
}

# Always-forbidden implementation/dependency patterns. The approved isolated
# login window uses `wry`; automation wrappers (`tauri`), browser drivers,
# CAPTCHA/WAF/rate-limit solvers and cookie jars remain forbidden.
hard_patterns='solve_captcha|captcha_solver|captcha_bypass|waf_bypass|anti_bot_bypass|rate_limit_bypass|ratelimit_bypass|cookie_store|reqwest::cookie|\.cookies[[:space:]]*\(|webdriver|selenium|playwright|puppeteer|cloudscraper|curl_cffi|tls_client|undetected_chromedriver|headless_chrome|chromiumoxide|fantoccini|thirtyfour|client_secret|CLIENT_SECRET|\btauri::|use[[:space:]]+tauri'

hits=$(grep -RInE --include='*.rs' --include='*.toml' -- "$hard_patterns" crates spikes tests 2>/dev/null || true)
if [ -n "$hits" ]; then
    printf '%s\n' "$hits" >&2
    err 'a prohibited implementation/dependency pattern is present'
fi

# Attestation hooks are permitted only in the dedicated QuickJS signer (and in
# test-only mock servers); everything else must not grow a second signer.
attestation_patterns='byted_acrawler|BogusSigner|sign_request|fn[[:space:]]+sign_[a-z]|document\.cookie'
attestation_hits=$(grep -RInE --include='*.rs' --include='*.toml' -- "$attestation_patterns" crates spikes tests 2>/dev/null \
    | grep -v '^crates/tiktok-web/src/signing.rs:' \
    | grep -v '^crates/tiktok-app/tests/mock_server.rs:' \
    | grep -vE 'fn[[:space:]]+sign_out([^[:alnum:]_]|$)' \
    || true)
if [ -n "$attestation_hits" ]; then
    printf '%s\n' "$attestation_hits" >&2
    err 'attestation hooks exist outside the approved QuickJS signer'
fi

# Positive architecture checks: signing must go through QuickJS running the
# page SDK with bounded memory, a stack limit, and an evaluation timeout.
if ! grep -q '^rquickjs\.workspace = true' crates/tiktok-web/Cargo.toml; then
    err 'tiktok-web does not depend on the approved rquickjs engine'
fi
if ! grep -q 'include_str!("browser_env.js")' crates/tiktok-web/src/signing.rs; then
    err 'the QuickJS browser environment is not embedded by the signer'
fi
if ! grep -q 'byted_acrawler\.init' crates/tiktok-web/src/signing.rs; then
    err 'the signer does not initialize TikTok webmssdk'
fi
if ! grep -q 'set_interrupt_handler' crates/tiktok-web/src/signing.rs; then
    err 'the QuickJS signer has no evaluation timeout guard'
fi
if ! grep -q 'set_memory_limit' crates/tiktok-web/src/signing.rs; then
    err 'the QuickJS signer has no memory limit'
fi
if ! grep -q 'signed_feed_page' crates/tiktok-web/src/signing.rs; then
    err 'the signed For You page entry point is missing'
fi

# Positive checks for the approved Phase 8 isolated login window: `wry` is an
# optional dependency of the desktop binary only, the login profile lives under
# the app-data profile root, and the dedicated session table is the only place
# authenticated cookies are stored.
wry_decls=$(grep -REn '^[[:space:]]*wry[[:space:]]*=' Cargo.toml crates/*/Cargo.toml 2>/dev/null || true)
if printf '%s\n' "$wry_decls" | grep -v '^Cargo.toml:' \
    | grep -v '^crates/tiktok-rs/Cargo.toml:[0-9]*:wry = { workspace = true, optional = true }' \
    | grep -q .; then
    printf '%s\n' "$wry_decls" >&2
    err 'wry must be declared only as an optional dependency of tiktok-rs'
fi
if ! grep -q 'login_profile("webview-login")' crates/tiktok-rs/src/main.rs; then
    err 'the isolated WebView login profile directory is missing'
fi
if ! grep -q 'wry::WebContext::new(Some(profile))' crates/tiktok-rs/src/main.rs; then
    err 'the WebView login does not use an isolated data directory'
fi
if ! grep -q 'CREATE TABLE IF NOT EXISTS session_cookies' crates/tiktok-store/src/lib.rs; then
    err 'the dedicated session_cookies table is missing'
fi
if ! grep -q 'x-csrf-token' crates/tiktok-web/src/signing.rs; then
    err 'authenticated requests do not send the CSRF token'
fi

# The redaction layer is a positive requirement: if it disappears, the guard is
# meaningless even when the patterns above are clean.
if ! grep -q 'pub fn redact_cookie_header' crates/tiktok-telemetry/src/lib.rs; then
    err 'telemetry redact_cookie_header is missing'
fi
if ! grep -q 'SENSITIVE_QUERY_KEYS' crates/tiktok-telemetry/src/lib.rs; then
    err 'telemetry SENSITIVE_QUERY_KEYS is missing'
fi

# No keyring or unrelated credential/token/cookie/session column may be added;
# the dedicated session_cookies row (name/value) is the only session storage.
secret_columns=$(grep -En '^[[:space:]]+(cookie|token|session|secret|password|credential)[[:space:]]' \
    crates/tiktok-store/src/lib.rs 2>/dev/null || true)
if [ -n "$secret_columns" ]; then
    printf '%s\n' "$secret_columns" >&2
    err 'the SQLite schema declares a credential-like column outside session_cookies'
fi

# Signed parameter names may be constructed only inside the approved QuickJS
# signer (and test mock servers), never by unrelated shipping code. The
# telemetry redaction list is the other allowed reference.
signed_hits=$(
    for file in $(grep -RIlE --include='*.rs' -- '(X-Bogus|X-Gnarly|X-Dynosaur|msToken|ttwid|sessionid|odin_tt|s_v_web_id|webmssdk)[[:space:]]*[:=]' crates spikes 2>/dev/null || true); do
        case "$file" in
            crates/tiktok-telemetry/src/lib.rs | crates/tiktok-web/src/signing.rs | */tests/*)
                continue
                ;;
        esac
        awk -v file="$file" '
            function brace_delta(text, tmp, opens, closes) {
                tmp = text
                opens = gsub(/\{/, "", tmp)
                tmp = text
                closes = gsub(/\}/, "", tmp)
                return opens - closes
            }
            {
                # Test-only items (`#[cfg(test)]` modules or helpers) may spell
                # fixture cookie names and values; skip their brace scope.
                if (skip_depth > 0) {
                    skip_depth += brace_delta($0)
                    if (skip_depth < 0) skip_depth = 0
                    next
                }
                if (pending_cfg) {
                    delta = brace_delta($0)
                    pending_cfg = 0
                    if (delta > 0) skip_depth = delta
                    next
                }
                if ($0 ~ /^[[:space:]]*#\[cfg\(test\)\]/) {
                    delta = brace_delta($0)
                    if (delta > 0) skip_depth = delta
                    else pending_cfg = 1
                    next
                }
                # Pure and inline comments document the boundary; ignore them.
                if ($0 ~ /^[[:space:]]*(\/\/|\*|\/\*)/) next
                if (index($0, "//") > 0) next
                if ($0 ~ /(X-Bogus|X-Gnarly|X-Dynosaur|msToken|ttwid|sessionid|odin_tt|s_v_web_id|webmssdk)[[:space:]]*[:=]/) {
                    print file ":" FNR ":" $0
                }
            }
        ' "$file"
    done
)
if [ -n "$signed_hits" ]; then
    printf '%s\n' "$signed_hits" >&2
    err 'shipping code constructs a signed-parameter key outside the approved signer'
fi

if [ "$fail" -ne 0 ]; then
    printf 'no-bypass: FAIL\n' >&2
    exit 1
fi
printf 'no-bypass: PASS\n'

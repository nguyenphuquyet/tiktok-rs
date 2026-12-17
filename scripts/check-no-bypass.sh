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

# Always-forbidden implementation/dependency patterns.
hard_patterns='solve_captcha|captcha_solver|captcha_bypass|waf_bypass|anti_bot_bypass|rate_limit_bypass|ratelimit_bypass|cookie_store|reqwest::cookie|\.cookies[[:space:]]*\(|webdriver|selenium|playwright|puppeteer|cloudscraper|curl_cffi|tls_client|undetected_chromedriver|headless_chrome|chromiumoxide|fantoccini|thirtyfour|client_secret|CLIENT_SECRET|\bwry::|\btauri::|use[[:space:]]+wry|use[[:space:]]+tauri'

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

# The redaction layer is a positive requirement: if it disappears, the guard is
# meaningless even when the patterns above are clean.
if ! grep -q 'pub fn redact_cookie_header' crates/tiktok-telemetry/src/lib.rs; then
    err 'telemetry redact_cookie_header is missing'
fi
if ! grep -q 'SENSITIVE_QUERY_KEYS' crates/tiktok-telemetry/src/lib.rs; then
    err 'telemetry SENSITIVE_QUERY_KEYS is missing'
fi

# The store schema must have no credential/token/cookie/session column.
secret_columns=$(grep -En '^[[:space:]]+(cookie|token|session|secret|password|credential)[[:space:]]' \
    crates/tiktok-store/src/lib.rs 2>/dev/null || true)
if [ -n "$secret_columns" ]; then
    printf '%s\n' "$secret_columns" >&2
    err 'the SQLite schema declares a credential-like column'
fi

# Signed parameter names may be constructed only inside the approved QuickJS
# signer (and test mock servers), never by unrelated shipping code. The
# telemetry redaction list is the other allowed reference.
signed_hits=$(grep -RInE --include='*.rs' -- "(X-Bogus|X-Gnarly|X-Dynosaur|msToken|ttwid|sessionid|odin_tt|s_v_web_id|webmssdk)[[:space:]]*[:=]" crates spikes 2>/dev/null \
    | grep -v '^crates/tiktok-telemetry/src/lib.rs:' \
    | grep -v '^crates/tiktok-web/src/signing.rs:' \
    | grep -v '/tests/' \
    | awk '
        {
            line = $0
            sub(/^[^:]*:[0-9]+:/, "", line)
            # A pure or inline comment is documentation of the boundary.
            if (line ~ /^[[:space:]]*(\/\/|\*|\/\*)/) next
            if (index(line, "//") > 0) next
            print
        }' || true)
if [ -n "$signed_hits" ]; then
    printf '%s\n' "$signed_hits" >&2
    err 'shipping code constructs a signed-parameter key outside the approved signer'
fi

if [ "$fail" -ne 0 ]; then
    printf 'no-bypass: FAIL\n' >&2
    exit 1
fi
printf 'no-bypass: PASS\n'

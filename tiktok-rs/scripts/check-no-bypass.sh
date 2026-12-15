#!/bin/sh
# Phase 0 no-bypass guard.
#
# Fails if the workspace gains code or a dependency that would cross the
# attestation/anti-bot boundary (ADR-0011) or log/store a credential.
# Runs offline in Linux CI and Git Bash; exits non-zero on any hit.

set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

fail=0
err() {
    printf 'NO-BYPASS FAIL: %s\n' "$*" >&2
    fail=1
}

# Hard implementation patterns. These must never appear anywhere in the tree.
hard_patterns='byted_acrawler|BogusSigner|sign_request|fn[[:space:]]+sign_[a-z]|solve_captcha|captcha_solver|captcha_bypass|waf_bypass|anti_bot_bypass|rate_limit_bypass|ratelimit_bypass|cookie_store|reqwest::cookie|\.cookies[[:space:]]*\(|webdriver|selenium|playwright|puppeteer|cloudscraper|curl_cffi|tls_client|undetected_chromedriver|headless_chrome|chromiumoxide|fantoccini|thirtyfour|client_secret|CLIENT_SECRET|document\.cookie|\bwry::|\btauri::|use[[:space:]]+wry|use[[:space:]]+tauri'

hits=$(grep -RInE --include='*.rs' --include='*.toml' -- "$hard_patterns" crates spikes tests 2>/dev/null || true)
if [ -n "$hits" ]; then
    printf '%s\n' "$hits" >&2
    err 'a prohibited implementation/dependency pattern is present'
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

# Signed parameters may be named only by the redaction list, never constructed by
# shipping code. Flag the query-key / assignment form (e.g. `msToken=`, `ttwid:`),
# which is what a signer or cookie harvester would build. A bare mention in a
# comment or an "unavailable" reason is documentation, not a bypass.
signed_hits=$(grep -RInE --include='*.rs' -- "(X-Bogus|X-Gnarly|msToken|ttwid|sessionid|odin_tt|s_v_web_id|webmssdk)[[:space:]]*[:=]" crates spikes 2>/dev/null \
    | grep -v '^crates/tiktok-telemetry/src/lib.rs:' \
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
    err 'shipping code constructs a signed-parameter key'
fi

if [ "$fail" -ne 0 ]; then
    printf 'no-bypass: FAIL\n' >&2
    exit 1
fi
printf 'no-bypass: PASS\n'

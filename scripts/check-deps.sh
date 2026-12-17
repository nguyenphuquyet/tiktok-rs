#!/bin/sh
# Phase 1 `cargo tree` assertions.
#
# The manifest-level guard in check-boundaries.sh is fast and offline; this
# script asks cargo itself for the resolved normal-dependency graph and asserts
# the same reconciled internal edges. It needs a working cargo and the crate
# sources, but no network (the lock file is already resolved).

set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

fail=0
err() {
    printf 'DEPS FAIL: %s\n' "$*" >&2
    fail=1
}

check_edges() {
    crate=$1
    shift
    allowed="$*"
    deps=$(cargo tree -p "$crate" --depth 1 --edges normal --prefix none 2>/dev/null \
        | tail -n +2 \
        | awk '{print $1}' \
        | grep '^tiktok-' \
        | sort -u || true)
    for dep in $deps; do
        ok=0
        for a in $allowed; do
            [ "$dep" = "$a" ] && ok=1
        done
        [ "$ok" = 1 ] || err "$crate -> $dep is not an allowed edge"
    done
}

check_edges tiktok-core
check_edges tiktok-parser
check_edges tiktok-web
check_edges tiktok-store
check_edges tiktok-media
check_edges tiktok-platform
check_edges tiktok-telemetry
check_edges tiktok-app tiktok-core tiktok-parser tiktok-store tiktok-web tiktok-media
check_edges tiktok-ui tiktok-core
check_edges tiktok-rs tiktok-app tiktok-core tiktok-media tiktok-parser tiktok-platform tiktok-telemetry tiktok-ui

# The default build must never pull a spike or an automation wrapper.
default_tree=$(cargo tree --edges normal --prefix none 2>/dev/null || true)
if printf '%s\n' "$default_tree" | grep -q '^spike-'; then
    printf '%s\n' "$default_tree" | grep '^spike-' >&2
    err 'a spike is reachable from the default-members build'
fi
if printf '%s\n' "$default_tree" | grep -Eq '^(tauri|headless_chrome|chromiumoxide|fantoccini|thirtyfour|webdriver|keyring|oauth2) '; then
    printf '%s\n' "$default_tree" | grep -E '^(tauri|headless_chrome|chromiumoxide|fantoccini|thirtyfour|webdriver|keyring|oauth2) ' >&2
    err 'a forbidden automation/keyring crate is reachable from the default build'
fi

# The headless (--no-default-features) build must stay free of the desktop
# login window stack; only the `window` feature may pull wry/tao/rfd.
headless_tree=$(cargo tree -p tiktok-rs --no-default-features --edges normal --prefix none 2>/dev/null || true)
if [ -z "$headless_tree" ]; then
    err 'cargo tree produced no headless tiktok-rs graph'
fi
if printf '%s\n' "$headless_tree" | grep -Eq '^(wry|tao|rfd) '; then
    printf '%s\n' "$headless_tree" | grep -E '^(wry|tao|rfd) ' >&2
    err 'the headless build pulled the WebView login dependencies'
fi
window_tree=$(cargo tree -p tiktok-rs --features window --edges normal --prefix none 2>/dev/null || true)
if ! printf '%s\n' "$window_tree" | grep -Eq '^wry '; then
    err 'the window feature does not resolve the isolated WebView dependency'
fi

if [ "$fail" -ne 0 ]; then
    printf 'deps: FAIL\n' >&2
    exit 1
fi
printf 'deps: PASS\n'

#!/bin/sh
# Phase 1 structural boundary checks.
#
# Runs on Linux CI and in Git Bash on Windows. It reads manifests and sources
# only; it never needs a network or a compiler. Any violation exits non-zero.
#
# What it enforces:
#   1. spikes stay out of the default workspace members;
#   2. deferred crates (api/auth/session/auth-webview) and apps/ do not exist;
#   3. every crate lists only its reconciled internal dependency edges;
#   4. no shipping crate depends on a spike or on a forbidden wrapper crate;
#   5. every shipping crate opts into #![forbid(unsafe_code)].

set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

fail=0
err() {
    printf 'BOUNDARY FAIL: %s\n' "$*" >&2
    fail=1
}

# 1. Workspace membership.
if ! grep -Eq '^default-members = \["crates/\*"\]' Cargo.toml; then
    err 'Cargo.toml default-members is not ["crates/*"] (spikes must not be default)'
fi
if ! grep -Eq '^members = \["crates/\*", "spikes/\*"\]' Cargo.toml; then
    err 'Cargo.toml members is not ["crates/*", "spikes/*"]'
fi

# 2. Deferred crates and the desktop app shell must not exist.
for dir in \
    crates/tiktok-api \
    crates/tiktok-auth \
    crates/tiktok-session \
    crates/tiktok-auth-webview \
    apps
do
    [ -e "$dir" ] && err "forbidden path exists: $dir (deferred to Phase 8; the binary lives at crates/tiktok-rs)"
done

# 3. Reconciled internal dependency edges.
#    Each call lists the only tiktok-* crates the directory may depend on.
check_crate() {
    dir=$1
    shift
    allowed="$*"
    manifest="$dir/Cargo.toml"
    if [ ! -f "$manifest" ]; then
        err "missing manifest: $manifest"
        return
    fi
    deps=$(grep -E '^tiktok-[a-z0-9-]+' "$manifest" | sed -E 's/^([a-z0-9-]+).*/\1/' | sort -u)
    for dep in $deps; do
        ok=0
        for a in $allowed; do
            [ "$dep" = "$a" ] && ok=1
        done
        [ "$ok" = 1 ] || err "$dir depends on $dep (not an allowed edge)"
    done
}

check_crate crates/tiktok-core
check_crate crates/tiktok-parser
check_crate crates/tiktok-web
check_crate crates/tiktok-store
check_crate crates/tiktok-media
check_crate crates/tiktok-platform
check_crate crates/tiktok-telemetry
check_crate crates/tiktok-app tiktok-core tiktok-parser tiktok-store tiktok-web tiktok-media
check_crate crates/tiktok-ui tiktok-core
check_crate crates/tiktok-rs tiktok-app tiktok-core tiktok-media tiktok-parser tiktok-platform tiktok-telemetry tiktok-ui

# 4a. No shipping crate may depend on a spike.
if grep -REn '^spike-[a-z0-9-]+' crates/*/Cargo.toml >/dev/null 2>&1; then
    grep -REn '^spike-[a-z0-9-]+' crates/*/Cargo.toml >&2
    err 'a shipping crate depends on a throwaway spike'
fi

# 4b. Forbidden wrapper / automation crates must never be a dependency.
#     cargo-deny enforces this too; this is the fast, offline guard. The
#     isolated login window's `wry`/`tao`/`rfd`/`url` are the only browser-shell
#     dependencies and must stay optional under the desktop binary.
forbidden_deps='tauri|headless_chrome|chromiumoxide|fantoccini|thirtyfour|webdriver|keyring|oauth2'
if grep -REn "^[[:space:]]*($forbidden_deps)[[:space:]]*=" crates/*/Cargo.toml spikes/*/Cargo.toml Cargo.toml >/dev/null 2>&1; then
    grep -REn "^[[:space:]]*($forbidden_deps)[[:space:]]*=" crates/*/Cargo.toml spikes/*/Cargo.toml Cargo.toml >&2
    err 'a forbidden wrapper/automation crate is declared'
fi

# 4c. The isolated WebView login window crates are optional and scoped to
#     tiktok-rs (plus the workspace dependency table).
for shell_dep in wry tao rfd; do
    decls=$(grep -REn "^[[:space:]]*${shell_dep}[[:space:]]*=" crates/*/Cargo.toml spikes/*/Cargo.toml Cargo.toml 2>/dev/null || true)
    bad=$(printf '%s\n' "$decls" \
        | grep -vE '^Cargo\.toml:[0-9]+:' \
        | grep -vE "^crates/tiktok-rs/Cargo\.toml:[0-9]+:${shell_dep} = \{ workspace = true, optional = true \}$" \
        || true)
    if [ -n "$bad" ]; then
        printf '%s\n' "$bad" >&2
        err "$shell_dep may only be an optional dependency of tiktok-rs"
    fi
done

# 5. Every shipping crate forbids unsafe.
for src in crates/*/src/lib.rs crates/tiktok-rs/src/main.rs; do
    [ -f "$src" ] || continue
    if ! grep -q '#!\[forbid(unsafe_code)\]' "$src"; then
        err "$src is missing #![forbid(unsafe_code)]"
    fi
done

if [ "$fail" -ne 0 ]; then
    printf 'boundaries: FAIL\n' >&2
    exit 1
fi
printf 'boundaries: PASS\n'

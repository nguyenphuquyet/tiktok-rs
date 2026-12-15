# Phase 2 — Implementation report

**Project:** `tiktok-rs`, a clean-room native Rust client for TikTok Web.
**Phase:** 2 — Read data plane (anonymous public reads + fixture fallback).
**Workspace:** `D:\tiktok-rs\tlkt\tiktok-rs`
**Date:** 2026-12-15
**Authority:** `research/IMPLEMENTATION_ROADMAP.md` §4 (Phase 2).

---

## 1. Executive summary

Phase 2 connects the existing Phase 1 shell to the public, anonymous read data plane without adding
signing, CAPTCHA solving, browser automation, a WebView, or an authenticated session. The binary
now reads the public `/foryou` SSR page, public cover thumbnails, the read-only first comment page,
the `@tiktok` public header, oEmbed metadata, and trending search suggestions. Every surface falls
back to the saved fixtures on a WAF challenge, rate limit, network error or parse failure; `--offline`
never opens a socket.

All Phase 2 gates pass locally:

- `cargo fmt --all -- --check` — exit 0
- `cargo clippy --workspace --all-targets --no-default-features -- -D warnings` — exit 0
- `cargo test --workspace --no-default-features -j 1` — **161 tests passed**, exit 0
- `cargo deny check` — advisories/bans/licenses/sources all ok, exit 0
- `cargo audit` — 373 dependencies, 0 vulnerabilities, exit 0
- `scripts/check-boundaries.sh` — PASS, exit 0
- `scripts/check-deps.sh` — PASS, exit 0
- `scripts/check-no-bypass.sh` — PASS, exit 0
- `cargo build -p tiktok-rs --features window -j 1` — exit 0

A bounded, redacted live probe (`--live-probe`) confirmed the public feed, anonymous `ttwid`
capture/persistence, a real 540×960 cover, the first read-only comment page (14 of 54 returned,
`has_more=true`), oEmbed (325×578), and 10 trending suggestions. The live `/@tiktok` profile read
returned a WAF challenge (`blocked:B1`) on that run; the client reported the typed gated state and
fell back to the saved profile fixture rather than crashing or bypassing the edge.

**Recommendation:** Phase 2 is ready for review/approval. Phase 3 (native playback) remains blocked
on a real H.264 GOP and is not claimed here.

---

## 2. Deliverable status

| Area | Status | Implementation / evidence |
|---|---|---|
| Anonymous HTTP/session layer | **Done** | `tiktok-web`: reqwest client, host allow-list, response/asset caps, single edge-issued `ttwid` capture/reuse (no cookie-jar API), typed classification (`Fetch`/`AssetFetch`), route builders for `/foryou`, `/@handle`, `/oembed`, `/api/comment/list/`, `/api/comment/list/reply/`, `/api/search/suggest/guide/`. |
| WAF / rate-limit classification | **Done** | HTTP 200 1,462-byte WAF stub classified as `Challenge`; `RateLimited` carries `Retry-After`; redirects, empty, HTTP errors, too-large and network errors are distinct states. No retry-on-challenge or bypass. |
| Identity persistence | **Done** | Anonymous client stores the edge-issued `ttwid` in the store's `meta` slot and reuses it only for TikTok page/API hosts; CDN asset requests never receive the identity cookie. Telemetry redacts cookie headers/query keys. |
| Parser coverage | **Done** | `tiktok-parser`: feed `/foryou` island extraction, profile header SSR parse, oEmbed parse, paged comments/replies parse, trending suggestions parse, plus existing fixture-integrity suite. |
| SQLite store + asset cache | **Done** | `tiktok-store`: schema v2 adds URL-hash-keyed `assets` cache and migration from v1; authors/items/meta repositories and raw-JSON retention intact; no credential/cookie/token columns. |
| Cover thumbnail pipeline | **Done** | `tiktok-app`: `ThumbnailService` checks memory cache, then SQLite asset cache, then fetches CDN cover without identity; `decode_cover` enforces dimension/pixel/allocation limits and image content-type; `tiktok-ui` derives real poster texture and ambient accent from decoded RGBA, with deterministic placeholder fallback. |
| Read-only comments | **Done** | `CommentService` fetches the first comment page (and replies endpoint in app service); UI renders author, text, likes/replies and total in the read-only comment drawer, with honest error/gated state when the live call fails. Composer remains gated. |
| Profile header + oEmbed | **Done** | `ProfileService` parses the anonymous SSR `@tiktok` header; `OEmbedService` parses oEmbed metadata. UI profile view renders nickname, verified pill, signature, followers/following/likes/videos with fixture fallback and gated grid/metadata panels. |
| Trending suggestions | **Done** | `SuggestService` parses the public guide endpoint; UI search view renders clickable trending suggestions and labels them non-personalised. |
| Binary wiring | **Done** | `tiktok-rs` default run attempts live reads with per-surface fixture fallback and redacted source note; `--offline` reads fixtures only; `--live-probe [--json]` prints only redacted categories/counts; `--open-comments` opens the drawer; window/screenshot run uses SQLite store, probe uses memory store. |
| UI ownership boundary | **Done** | UI owns no I/O. Binary maps parser/app data into public UI view models (`FeedCard`, `CommentThread`/`CommentView`, `ProfileView`, `SuggestionView`); `tiktok-ui` still depends only on `tiktok-core`/`egui`. |
| Fixture/offline reproducibility | **Done** | `--offline` and all tests use saved fixtures (`foryou`, comments, `@tiktok` profile, suggestions, synthetic 4×4 warm `thumb_sample.png`). Deterministic screenshots captured below. |
| Bounded redacted live probe | **Done** | `--live-probe` run succeeded; report contains only states/categories, public counts and the public feed item id — no URLs, queries, captions, cookies or raw bodies. |

---

## 3. What changed by crate

| Crate | Phase 2 additions |
|---|---|
| `tiktok-web` | Request/response classification, `WebClient` with timeout and host policy, manual `ttwid` capture/attach, asset fetch path that strips identity, size caps, route builders. |
| `tiktok-parser` | Typed models and parsers for profile SSR headers, oEmbed, comment pages/replies and suggestions; raw feed parsing retained. |
| `tiktok-store` | Schema v2 (`assets` table/index), v1→v2 migration, asset put/get/count/limit handling; schema test still asserts no credential-like columns. |
| `tiktok-app` | `AnonymousClient`, identity load/save, live and fixture `FeedService`, `ThumbnailService` with memory+SQLite cache, `CommentService` (pages/replies), `ProfileService`, `SuggestService`, `OEmbedService`, `decode_cover`, error mapping. |
| `tiktok-ui` | Real poster override + `Poster::from_rgba` ambient accent, read-only comment drawer/data, profile header view, clickable trending suggestions, `Environment.source` in Settings, updated Phase 2 copy and tests. |
| `tiktok-rs` | Live/offline data loading and per-surface fallback, SQLite/memory store selection, redacted probe and error categories, `--offline`/`--live-probe`/`--open-comments`, window wiring, CLI tests. |
| `scripts/check-*.sh` | Reconciled `tiktok-app -> tiktok-store` allowed edge (already present in the Phase 2 crate manifest) in boundaries and `cargo tree` assertions. |

---

## 4. Gate and test results

### 4.1 Commands

Run from `D:\tiktok-rs\tlkt\tiktok-rs` with the local Rust GNU toolchain, `CARGO_INCREMENTAL=0`,
and `-j 1`:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --no-default-features -- -D warnings
cargo test --workspace --no-default-features -j 1
cargo deny check
cargo audit
# Git Bash in this environment:
sh scripts/check-boundaries.sh
sh scripts/check-deps.sh
sh scripts/check-no-bypass.sh
cargo build -p tiktok-rs --features window -j 1
```

### 4.2 Test totals

| Suite | Tests |
|---|---:|
| `tiktok-app` unit | 9 |
| `tiktok-app` mock-server integration (`tests/mock_server.rs`) | 13 |
| `tiktok-store` unit | 7 |
| `tiktok-core` unit | 6 |
| `tiktok-parser` unit | 11 |
| `tiktok-parser` fixture integrity | 4 |
| `tiktok-media` unit | 7 |
| `tiktok-rs` binary unit | 4 |
| `tiktok-rs` CLI integration (`tests/cli.rs`) | 10 |
| `tiktok-telemetry` unit | 7 |
| `tiktok-platform` unit | 6 |
| `tiktok-ui` unit | 57 |
| `tiktok-web` unit | 20 |
| **Total** | **161** (0 failed, 0 ignored; doc-tests 0) |

The app mock-server suite exercises live service paths against a local wiremock server; no test
contacts TikTok or any external host. Offline fixture runs never open a socket.

### 4.3 Supply chain

- `cargo deny check`: `advisories ok, bans ok, licenses ok, sources ok` (exit 0).
- `cargo audit`: loaded 1,650 security advisories; scanned 373 crate dependencies in `Cargo.lock`;
  no vulnerabilities reported (exit 0).

### 4.4 Structural guards

- `scripts/check-boundaries.sh`: `boundaries: PASS` — deferred crates absent, reconciled internal
  edges only, no spike or wrapper/automation dependencies, every shipping crate `forbid(unsafe_code)`.
- `scripts/check-deps.sh`: `deps: PASS` — resolved `cargo tree` graph matches allowed edges and no
  spike is reachable from default members.
- `scripts/check-no-bypass.sh`: `no-bypass: PASS` — no signer/anti-bot bypass patterns, no forbidden
  WebView/automation crates, no credential-like schema columns, no signed-parameter construction in
  shipping code; telemetry redaction layer present.

---

## 5. Bounded live public probe (redacted)

Command (no-window build, memory store, bounded public reads only):

```sh
target\debug\tiktok-rs.exe --live-probe
```

Observed redacted output:

```text
live-probe=anonymous (redacted: no URLs, queries or cookie values)
store="memory"
client="ok"
feed={"first_item_id":"7716024078561234196","items":2,"state":"ok"}
identity={"captured":true,"saved":true}
thumbnail={"height":960,"source":"live-feed","state":"ok","width":540}
comments={"has_more":true,"item_source":"live-feed","returned":14,"state":"ok","total":54}
oembed={"has_embed_product_id":true,"height":578,"state":"ok","width":325}
profile={"state":"blocked:B1"}
suggestions={"count":10,"state":"ok"}
```

Interpretation:

- `/foryou` returned the expected two-item anonymous sample, but rotated to a different first public
  item id than the saved fixture (known roadmap risk Q5). Counts/state only are recorded here.
- The edge issued the anonymous identity cookie on the first page response; the client captured and
  persisted it to the store's `meta` slot. No cookie value is printed or stored in this report.
- The real cover was fetched from the CDN without the identity cookie, decoded, and cached; the
  probe reports only dimensions and state.
- The first comment page loaded read-only: 54 total, 14 returned, more available. No comment text is
  printed or stored in this report.
- oEmbed parsed with dimensions and embed product id.
- `/@tiktok` answered with the edge's WAF challenge stub (`blocked:B1`). The client classified it as
  a terminal barrier, did not retry or bypass it, and returned a typed gated state.
- Trending suggestions returned 10 entries.

The raw probe output file was deleted and is not committed. No cookies, tokens, raw HTML/JSON
captures, URLs, queries or comment texts were committed.

---

## 6. Screenshots

All screenshots were captured with the window feature using deterministic offline fixtures:

```sh
target\debug\tiktok-rs.exe --offline --screenshot ..\implementation\phase2-screenshots\<name>.png \
  --route <route> --nav expanded --theme <theme> --size 1280x800 --frames 24
```

| File | What it shows |
|---|---|
| `implementation/phase2-screenshots/foryou-light.png` | Light For You feed with real decoded cover poster, derived ambient tint, item caption/actions/controls, Phase 2 status strip. |
| `implementation/phase2-screenshots/foryou-dark.png` | Same feed in dark theme, showing poster/accent and glass layout preserved from Phase 1. |
| `implementation/phase2-screenshots/comments-drawer.png` | Read-only comment drawer opened with `--open-comments`: real fixture thread total/comments and gated composer. |
| `implementation/phase2-screenshots/profile-tiktok.png` | `@tiktok` profile view with real parsed fixture header: verified pill, signature, counts, gated grid/metadata panels. |
| `implementation/phase2-screenshots/search-suggestions.png` | Search route with trending suggestion buttons from the public suggest fixture, explicit query label, gated result list. |
| `implementation/phase2-screenshots/settings-source.png` | Settings data-and-platform section showing the redacted data-source note (`fixtures (offline; no network)`) and data path. |

Note: the saved `@tiktok` profile fixture is used in the profile screenshot because the live probe's
profile read was WAF-challenged (`blocked:B1`). The default live run falls back the same way and
records the redacted reason in the Settings source line.

---

## 7. Boundaries and known limits

1. **No attestation bypass.** The client never generates `X-Bogus`/`X-Gnarly`/`msToken` or signed
   parameters, never solves CAPTCHAs, never retries a challenge, and has no browser automation,
   WebView, `wry`/`tauri`, `tiktok-auth`, or `tiktok-session` dependency. A WAF or rate-limit
   response is a typed gated/fallback state.
2. **Anonymous identity only.** The single `ttwid` the edge issues is kept in memory/SQLite meta and
   attached only to TikTok page/API requests; CDN/cover requests never carry it. No authenticated
   session, login cookie or credential is stored. There are no credential columns in SQLite.
3. **Live profile is edge-dependent.** The bounded probe received a WAF challenge for `/@tiktok`.
   The client's profile view and fallback path are proven against the saved SSR fixture; live
   profile availability depends on the edge not challenging that route.
4. **Live feed rotates.** The public `/foryou` sample returned a different first item id in the
   probe than the recorded fixture. The client handles any returned two-item sample; fixture mode
   keeps the demo reproducible.
5. **No video playback yet.** Playback remains a poster with a deterministic placeholder fallback;
   there is no H.264 decode or real audio. Phase 3 remains blocked on obtaining an authorized H.264
   GOP and is not claimed here.
6. **First comment page only in the UI.** The app service has paged comments/replies support and the
   live probe confirmed paging metadata, but the Phase 2 drawer renders the first page and its
   read-only state; full pagination/virtualisation is later roadmap work.
7. **Fixture fallback is explicit.** When a live surface fails, its fallback is recorded in the
   redacted Settings source note. If live feed succeeded but live comments failed, the drawer shows
   the comments error instead of mismatched fixture comments; the feed itself may still use live
   data. `--offline` forces fixtures and never opens a socket.

---

## 8. Reproduce checklist

```sh
cd D:\tiktok-rs\tlkt\tiktok-rs

# Formatting / lint / tests (CI-safe no-window build)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --no-default-features -- -D warnings
cargo test --workspace --no-default-features -j 1

# Supply chain and structural guards
cargo deny check
cargo audit
sh scripts/check-boundaries.sh
sh scripts/check-deps.sh
sh scripts/check-no-bypass.sh

# Window build / deterministic offline screenshots
cargo build -p tiktok-rs --features window -j 1
target\debug\tiktok-rs.exe --offline --screenshot ..\implementation\phase2-screenshots\foryou-light.png --route /foryou --nav expanded --theme light --size 1280x800 --frames 24

# Optional bounded live probe (redacted output; manual run only)
target\debug\tiktok-rs.exe --live-probe
```

**Approval requested:** review Phase 2 and approve proceeding to Phase 3 (native playback) only
after a real authorized H.264 GOP is available.

# ADR-0007 — Cache Strategy

**Status:** Accepted
**Date:** 2026-12-14
**Related:** `ADR-0006-database.md`, `TIKTOK_DATA_MODELS.md` §3, `MEDIA_PIPELINE_ARCHITECTURE.md` §3,
`SECURITY_REVIEW.md` S11, `LEGAL_AND_COMPLIANCE.md` §3

---

## Context

The app must feel instant on a warm start while being honest about what it may keep.

Three different kinds of data have three different lifecycles:

| Data | Volatility | Size | Legal sensitivity |
|---|---|---|---|
| Video/account **metadata** (JSON-derived rows) | changes slowly; counters change often | KB per item | low; it is the user's own public data |
| **Covers/avatars** (images) | URL is re-signed, content is static; documented **6 h TTL** | 50–500 KB each | low, but it is TikTok-hosted content: display, don't archive |
| **Documents** (settings, window state, session flags) | user-driven | tiny | low |
| **Playback bytes** | n/a | n/a | **none may be cached** — no media URL exists, and caching it would be a rights problem |

The last row is the decision that shapes everything else: this is a **metadata and image cache**,
not a media cache. Any design that quietly grows a "download for offline" mode would contradict
`LEGAL_AND_COMPLIANCE.md` §3 and the capability matrix (3.4 BLOCKED).

p04 adds a transfer nuance: block/range prefetching completes 2.3× faster on a slow link but costs
an extra RTT to start; for short clips the sequential path wins on time-to-first-frame. Caching
policy must therefore not assume "more parallel = better".

## Decision

**A hybrid four-tier cache, with explicit ownership and TTLs.**

### Tier 1 — SQLite records (durable, authoritative for local state)

Metadata rows (`account`, `video`, `cursor`, `playback`) live in SQLite (`ADR-0006`). They are the
offline source of truth for *what was fetched*, not for *what TikTok currently says*. Each row
carries `fetched_at`; a page older than the refresh window is served with a "cached" indicator.

### Tier 2 — Asset files (content-addressed on disk)

Covers and avatars are written to `<cache>/assets/<kind>/<hash>` and registered in the `asset`
table (`url_hash`, `path`, `bytes`, `expires_at`, `fetched_at`).

* Hash the **CDN object path** where possible, not the full signed URL, so a re-signed URL reuses
  the cached bytes (`TIKTOK_DATA_MODELS.md` §3 note). Until that refinement lands, keying on the
  URL is acceptable but causes duplicate entries after each re-sign.
* `expires_at` comes from the URL's `x-expires` parameter when present, else `fetched_at + 6 h`.
* Reads are **lazy-expiring**: an expired asset is not returned as fresh; it is either refreshed
  in the background or the UI shows a placeholder.
* Files are written to a temp name and renamed; a crash never leaves a half-written cover that
  later decodes as a broken image.

### Tier 3 — Decoded-image memory cache (bounded by pixels, not bytes)

A small LRU of decoded textures/bitmaps for the visible page plus one screen of scroll-ahead.
Bounded by **total decoded pixels** (e.g. 64 MP) rather than item count, because a 4K cover and a
thumbnail are not comparable. Evicted on memory pressure and on navigation.

### Tier 4 — Documents (atomic files)

Settings, window geometry, and feature flags are JSON/TOML files written with
`write temp → fsync → rename`. No partial document is ever read. Schema-versioned with a
`version` field and a forward-only migration on load.

### TTL and refresh policy

| Item | Fresh | Serve-stale | Refresh trigger |
|---|---|---|---|
| Video metadata page | 15 min | up to 7 days | foreground refresh, pull-to-refresh, explicit retry |
| Counters (likes/views) | 15 min | 7 days | same page refresh; never a separate request per counter |
| Cover image | 6 h (documented) | until re-resolve succeeds | on expiry, re-resolve via `/v2/video/query/`, then refetch |
| Avatar | 24 h | 30 days | on profile load |
| Cursor state | no TTL | indefinite | replaced on every successful page |
| Negative result (404/403) | 60 s | — | avoid hammering a dead id |

### Eviction

* **Byte budget** for Tier 2, default **512 MiB**, user-configurable (0 = disabled).
* **LRU by `fetched_at`**, evicting whole assets and their files; never evict the asset currently
  displayed, nor the current page's covers.
* Eviction runs after a write batch, not on every read, and is a single `store` task operation so
  it cannot race a fetch.
* Disk-full is a normal event: stop caching, keep serving from what exists, warn once
  (`MEDIA_PIPELINE_ARCHITECTURE.md` §7).

### Offline behaviour

A cache read and a network read return the **same domain type** (`VideoPage`), with a
`from_cache: bool` flag. Offline is not a separate screen; it is a badge. A failed refresh leaves
the stale page visible and surfaces a retry, rather than clearing the screen.

## Explicitly not cached

1. **Media bytes of any kind.** There is no legitimate source, so there is nothing to cache. The
   absence is enforced by the type system (`PlaybackSource::Unavailable`).
2. **Tokens or `Authorization` headers.** Keyring only (`ADR-0004`).
3. **Other users' data.** The API does not return it; the cache must not invent a table for it.
4. **Full raw API responses** in the main database. A size-capped debug ring may keep the last N
   responses with `log_id` when debugging is enabled (`TIKTOK_DATA_MODELS.md` §5.3).
5. **Anything derived from the web client.** No scraped HTML, no player bundles.

## Consequences

**Positive**

* Warm start shows content in milliseconds (p02: 6.67 ms cold open for 50k rows).
* Covers survive the 6 h URL expiry without a visible flash, because the bytes are local.
* A byte budget makes disk usage predictable and user-controlled.
* "Clear cache" and "clear history" are distinct, honest operations.

**Negative / risks**

* **Stale-by-design**: a user can see week-old metadata offline. The "cached" badge and timestamp
  are mandatory, not decorative.
* **Duplicate assets** until object-path hashing lands.
* **Cache poisoning via signed URLs**: a URL is bearer-like; a leaked cache path is not a leak of
  the URL, but logs must still not print query strings.
* **Privacy**: a cover cache plus history is a behavioural profile. Local-only, one-click clear,
  no analytics upload (`SECURITY_REVIEW.md` S11).

## Invariants

1. **A cached cover is never presented as fresh after `expires_at`.**
2. **Eviction never removes the currently displayed item** or the current page.
3. **Every write is atomic** (temp + rename for files, transaction for rows).
4. **The cache is disposable.** Deleting the cache directory must never lose account state; the
   app re-fetches. If it does lose state, that state was in the wrong tier.
5. **No media URL is stored anywhere**, because none is obtained.
6. **Cache keys are derived from TikTok identifiers**, not from user input, except for the manual
   link-preview path which is keyed by the normalised URL.
7. **Clear-history deletes** `playback`, `asset` rows, asset files, and the decoded-image memory
   cache in one operation, and reports the bytes freed.

## Evidence

* `[F]` `cover_image_url` "TTL of 6 hours" and the instruction to re-resolve after expiry —
  `tiktok-api-v2-video-object`, `display-api-get-started`, 2026-11-26.
* `[F]` p02: 6.67 ms cold open and 89.6 µs page queries at 50k rows; JSON 168 ms / 691.1 µs
  per-author.
* `[F]` p04: parallel ranges 2.3× throughput, +1 RTT to first byte; sequential better for short
  clips.
* `[F]` Legal: display of metadata and covers is within the API grant; archiving/re-hosting media is
  not (`LEGAL_AND_COMPLIANCE.md` §3).
* `[A]` (M) 512 MiB is a reasonable default budget for a desktop image cache; 64 MP for decoded
  textures.
* `[U]` Whether CDN cover URLs are stable across regions/edges (`TIKTOK_NETWORK_RESEARCH.md` §7).

## Revisit triggers

* Object-path hashing lands → migrate `asset.url_hash` and drop URL-keyed duplicates.
* A licensed media source appears → this ADR needs a **separate** media-cache decision with rights
  analysis; do not extend Tier 2 by default.
* Measured cache hit rate below ~60% on a warm start → revisit the 15-minute metadata window.
* Users report disk growth beyond budget → audit eviction ordering and in-flight pins.

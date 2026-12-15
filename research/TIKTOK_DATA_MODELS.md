# TikTok Data Models

> **V1 — official-API models.** Still valid for the Developer API surface. V2's wire models and
> storage schema are in `RUST_CLIENT_ARCHITECTURE.md` §7–§8; the "gaps" below are exactly why the
> V2 data plane is HTML-first (`ADR-0012`).

**Observed:** 2026-12-14 against the Display API reference (2026-11-26) and the Embed Player
reference (2026-12-07). This document defines the canonical Rust types for TikTok-RS, the
storage schema that backs them, and — importantly — the **gaps** the official models leave
for a player.

All structs are documentation, not production code. Names follow `serde` conventions with
`snake_case` fields matching the JSON keys exactly, so `#[serde(rename_all)]` is not needed.

---

## 1. Wire models (official)

### 1.1 Envelope

Every Display API response is:

```rust
#[derive(Debug, Deserialize)]
pub struct ApiEnvelope<T> {
    pub data: Option<T>,
    pub error: ApiError,
}

#[derive(Debug, Deserialize)]
pub struct ApiError {
    /// "ok" on success.
    pub code: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub log_id: String,
}
```

`[F]` The examples show `error` **always present**, with `code: "ok"` on success. Do not model
it as `Option` and do not rely on the HTTP status alone.

### 1.2 User info

```rust
#[derive(Debug, Deserialize)]
pub struct UserInfoData {
    pub user: User,
}

#[derive(Debug, Deserialize)]
pub struct User {
    /// TikTok's per-app user id (not the handle).
    pub open_id: String,
    /// Cross-app id, present when the app is approved for it.
    pub union_id: Option<String>,
    pub avatar_url: String,
    pub display_name: String,
    #[serde(default)]
    pub bio_description: String,
    #[serde(default)]
    pub profile_deep_link: String,
    #[serde(default)]
    pub is_verified: bool,
    pub follower_count: Option<i64>,
    pub following_count: Option<i64>,
    pub likes_count: Option<i64>,
    /// Granted scopes for this token, comma-separated in the raw field list.
    pub video_count: Option<i64>,
}
```

`[F]` `/v2/user/info/` is `GET` with `?fields=`; unrequested fields are absent, hence the
`Option`s. `open_id` is **not** a handle and cannot be turned into `@username` through this API.

### 1.3 Video Object

```rust
#[derive(Debug, Clone, Deserialize)]
pub struct Video {
    /// 19-digit id, a.k.a. item_id. TEXT, never a number.
    pub id: String,
    /// UTC Unix seconds.
    pub create_time: i64,
    /// Signed CDN URL, TTL 6 h.
    pub cover_image_url: String,
    pub share_url: String,
    pub video_description: String,
    /// Seconds.
    pub duration: i32,
    pub height: i32,
    pub width: i32,
    pub title: String,
    pub embed_html: String,
    pub embed_link: String,
    pub like_count: i64,
    pub comment_count: i64,
    pub share_count: i64,
    pub view_count: i64,
    /// AI-generated content flag (added in the 2026 schema).
    #[serde(default)]
    pub is_aigc: bool,
}
```

`[F]` Field list and types from `/docs/en/tiktok-api-v2-video-object` (2026-11-26). Notes:

* **`id` must be `String`.** It is 19 digits (`12345123451234512345` in the docs) which exceeds
  `2^53`; parsing it as a JSON number silently corrupts the low digits. This was the exact
  failure mode p02 was written to avoid.
* `create_time` is **seconds**; `/video/list/`'s `cursor` is **milliseconds**. Mixing them is
  the most likely off-by-1000 bug in the whole client.
* `duration` is `i32` seconds, so sub-second precision does not exist. A 0-second video is
  legal (the docs' example shows `duration: 2` for a 2 s clip).
* There is **no** `play_url`, `download_url`, `bitrate_info`, `dash`, `hls`, `drm`, or
  `width/height` of any playable rendition. The object describes, it does not deliver.

### 1.4 Video list / query

```rust
#[derive(Debug, Deserialize)]
pub struct VideoListData {
    pub videos: Vec<Video>,
    /// UTC Unix **milliseconds**; pass back verbatim.
    pub cursor: i64,
    pub has_more: bool,
}

#[derive(Debug, Serialize)]
pub struct VideoListRequest {
    /// Omit for the first page.
    pub cursor: Option<i64>,
    /// Default 10, max 20.
    pub max_count: Option<u8>,
}

#[derive(Debug, Serialize)]
pub struct VideoQueryRequest {
    pub filters: VideoQueryFilters,
}

#[derive(Debug, Serialize)]
pub struct VideoQueryFilters {
    pub video_ids: Vec<String>,
}
```

`[F]` `max_count` max 20; `cursor` is a UTC ms timestamp and may be a custom one ("fetch videos
posted before this timestamp"). `[A]` (H) `/video/query/` accepts a bounded id list; the docs
show 2 ids and do not state a maximum. Cap at 20 client-side to match the list endpoint.

---

## 2. Internal models

The wire model is deliberately *thin*. The app model adds local state, a playback descriptor,
and provenance.

### 2.1 Feed item

```rust
pub struct FeedItem {
    pub video: Video,
    /// Where this record came from: which account, which query, when.
    pub source: Source,
    /// Cover cached locally, with the expiry we observed at fetch time.
    pub cover: Option<CachedAsset>,
    /// Local playback position, seconds.
    pub resume_at: Option<f32>,
    /// Last time we successfully re-resolved the cover.
    pub cover_refreshed_at: Option<OffsetDateTime>,
}

pub enum Source {
    /// The authorizing user's own public videos.
    OwnProfile { open_id: String },
    /// A video re-resolved by id (e.g. after a cover expired).
    Queried { open_id: String },
    /// Manually pasted share link, resolved through oEmbed/metadata.
    Manual { url: String },
}
```

**Design note `[F]`.** There is no `ForYou` variant, because no supported surface produces one.
If a variant for an unsupported source were added, every code path that displays it would be
displaying data obtained in breach of the ToS. Keep the enum closed.

### 2.2 Playback descriptor — the gap, modelled explicitly

```rust
/// What we can actually hand to a renderer.
pub enum PlaybackSource {
    /// No playable media is available from the official API.
    Unavailable { reason: UnavailableReason },
    /// A local file the user owns (imported, downloaded by them elsewhere).
    LocalFile { path: PathBuf },
    /// HLS/DASH manifest, if a licensed source ever supplies one.
    Manifest { url: String, kind: ManifestKind, expires_at: Option<OffsetDateTime> },
    /// Delegate to TikTok's own player inside a web surface.
    Embed { url: String },
}

pub enum UnavailableReason {
    /// The Display API returned metadata only.
    NoMediaUrlInApi,
    /// A URL existed but expired and could not be re-resolved.
    Expired,
    /// Policy: this build does not fetch media outside an authorised surface.
    PolicyRestricted,
}
```

**Why this type exists.** The single most common design mistake would be
`Video { play_url: String }` with a `todo!()`. Making "there is no media" a first-class state
forces every screen to decide what it shows: a cover with a "watch on TikTok" action, an embed,
or a native player for a file the user already has. `PlaybackSource` is the type that encodes the
project's central finding.

### 2.3 Account and token

```rust
pub struct Account {
    pub open_id: String,
    pub display_name: String,
    pub avatar_url: String,
    pub scopes: Vec<String>,
    /// Stored in the OS keyring, never in SQLite.
    pub tokens: TokenSet,
}

pub struct TokenSet {
    pub access_token: SecretString,
    pub refresh_token: SecretString,
    pub access_expires_at: OffsetDateTime,
    pub refresh_expires_at: OffsetDateTime,
    pub token_type: String, // "Bearer"
}
```

`[F]` 2 h / 180 d lifetimes, rotating refresh token (`.../login-kit-manage-user-access-tokens`,
2026-11-30). The type must make rotation hard to get wrong: a `TokenSet` is *replaced*, never
mutated in place, so a stale refresh token cannot be reused by accident.

---

## 3. Storage schema

SQLite, WAL, `synchronous=NORMAL` (justified by p02). Documents (settings, window state, session
blobs) stay as files, per `ADR-0006` / `ADR-0007`.

```sql
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE account (
    open_id        TEXT PRIMARY KEY,
    display_name   TEXT NOT NULL,
    avatar_url     TEXT NOT NULL,
    scopes         TEXT NOT NULL,          -- comma-separated, as returned
    added_at       INTEGER NOT NULL
);

CREATE TABLE video (
    id             TEXT PRIMARY KEY,       -- 19 digits, never INTEGER
    open_id        TEXT NOT NULL REFERENCES account(open_id) ON DELETE CASCADE,
    create_time    INTEGER NOT NULL,       -- UTC seconds
    duration_s     INTEGER NOT NULL,
    width          INTEGER NOT NULL,
    height         INTEGER NOT NULL,
    title          TEXT NOT NULL,
    description    TEXT NOT NULL,
    share_url      TEXT NOT NULL,
    embed_link     TEXT NOT NULL,
    cover_url      TEXT NOT NULL,
    cover_expires  INTEGER,                -- unix seconds, from x-expires when present
    like_count     INTEGER,
    comment_count  INTEGER,
    share_count    INTEGER,
    view_count     INTEGER,
    is_aigc        INTEGER NOT NULL DEFAULT 0,
    fetched_at     INTEGER NOT NULL
);

CREATE INDEX video_feed   ON video(open_id, create_time DESC);
CREATE INDEX video_recent ON video(create_time DESC);
CREATE INDEX video_cover  ON video(cover_expires) WHERE cover_expires IS NOT NULL;

CREATE TABLE cursor (
    open_id        TEXT NOT NULL,
    endpoint       TEXT NOT NULL,          -- 'video.list'
    value          INTEGER NOT NULL,       -- UTC ms
    has_more       INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    PRIMARY KEY (open_id, endpoint)
);

CREATE TABLE playback (
    video_id       TEXT PRIMARY KEY REFERENCES video(id) ON DELETE CASCADE,
    position_ms    INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE asset (
    url_hash       BLOB PRIMARY KEY,       -- blake3 of the signed URL
    video_id       TEXT REFERENCES video(id) ON DELETE CASCADE,
    kind           TEXT NOT NULL,          -- 'cover' | 'avatar'
    path           TEXT NOT NULL,
    bytes          INTEGER NOT NULL,
    expires_at     INTEGER,
    fetched_at     INTEGER NOT NULL
);
```

**Notes `[F]`/`[A]`:**

* `id TEXT PRIMARY KEY` — see §1.3.
* `cover_expires` is derived from the `x-expires` query parameter when present, else
  `fetched_at + 6 h` (the documented TTL). Storing both lets the refresher be conservative.
* `asset.url_hash` keys by URL because the same cover is re-signed with different query strings;
  hashing the *object path* would be better and is the intended refinement. `[A]` (M)
* No table stores a media URL, because there is nowhere legitimate to get one.
* No `description` FTS index yet; add only when search exists, which it cannot via the official
  API.

---

## 4. Mapping: official model vs. what a player needs

| Player need | Official field | Status |
|---|---|---|
| Stable item id | `Video.id` | `[F]` present |
| Poster frame | `Video.cover_image_url` | `[F]` present, 6 h TTL |
| Aspect ratio | `width`/`height` | `[F]` present |
| Duration | `duration` (s) | `[F]` present, integer seconds |
| Title/description | `title`, `video_description` | `[F]` present |
| Author identity | `/v2/user/info/` for the token's user only | `[F]` partial |
| Author of *this* video | — | **`[F]` absent** |
| Playable stream (progressive) | — | **`[F]` absent** |
| Playable manifest (HLS/DASH) | — | **`[F]` absent** |
| Bitrate ladder / variants | — | **`[F]` absent** |
| Audio track separately | — | **`[F]` absent** |
| Captions / subtitles | — | **`[F]` absent** |
| Music metadata | — | **`[F]` absent** |
| DRM / licence endpoint | — | **`[F]` absent** |
| Region/age restrictions | — | **`[F]` absent** |
| Comments | — | **`[F]` absent** |
| "Watch in app" deep link | `share_url`, `profile_deep_link` | `[F]` present |
| Embeddable player | `embed_link`, `embed_html` | `[F]` present |

Eight of the sixteen rows are absent, and they are the eight a player cannot work without. That
table is the data-model form of the blocker.

---

## 5. Serialization and compatibility rules

1. **Never** `#[serde(deny_unknown_fields)]` on API models. TikTok adds fields (2026 added
   `is_aigc`); denying unknown fields turns an additive change into an outage. `[H]` (H)
2. Default every optional field and every counter; missing counters are common when `fields=`
   is sparse. `[F]`
3. Keep the raw JSON of each response for one release cycle when debugging is enabled
   (`log_id` is the only useful support handle). Store it in a separate, size-capped debug ring,
   never in the main DB. `[A]` (M)
4. Treat `error.code` as the source of truth, not HTTP status: the examples show `200` with
   `error.code != "ok"`. `[F]`
5. Ids are compared as strings, never parsed to `u64`, even though they look numeric. `[F]`

---

## 6. Conclusion

The official data model is rich enough for a **catalogue**: who the authorizing user is, what
they posted, when, how it was received, and a cover image. It is deliberately empty where a
*player* needs it. TikTok-RS should model that emptiness explicitly (`PlaybackSource`) rather
than pretend a media URL will appear, and should keep the storage schema ready for the day a
licensed source does.

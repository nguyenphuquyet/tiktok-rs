//! SQLite persistence and the bounded media cache index.
//!
//! Phase 0 stores what the read plane needs: authors, item summaries and a
//! small key/value table. Phase 8 adds an explicit authenticated-session store:
//! the `session_cookies` table (schema v5) holds only the cookies the isolated
//! WebView login handed to the app. Every other table remains credential-free,
//! and a test asserts that.
//!
//! Phase 5 adds [`MediaCache`]: the index lives in the `media_cache` table
//! (schema v3) while the media bytes live in an atomically-written file per
//! entry. Eviction is oldest-`last_used_at` first and every file is removed
//! together with its row, so a clear really clears.
//!
//! Clocks are injected as `fetched_at`/`now` arguments. The store never calls
//! `SystemTime::now`, which keeps tests deterministic.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

/// Current schema version stored in `PRAGMA user_version`.
///
/// v2 adds the content cache (`assets`), keyed by a hash of the URL. v3 adds
/// the on-disk media-cache index (`media_cache`). v4 adds the local-only
/// saved/liked/watch-history snapshot table (`library_items`). v5 adds the
/// authenticated-session cookie table (`session_cookies`).
pub const SCHEMA_VERSION: i64 = 5;

/// Default media-cache disk budget: 384 MiB, inside the 256–512 MiB range the
/// roadmap allows for a desktop session.
pub const DEFAULT_MEDIA_BUDGET_BYTES: u64 = 384 * 1024 * 1024;

/// Media cache keys are lowercase SHA-256 hex. The shape is validated before a
/// key ever reaches the filesystem, so `..` and separators cannot be smuggled
/// into a path.
pub const MEDIA_CACHE_KEY_LEN: usize = 64;

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS authors (
    id          TEXT PRIMARY KEY,
    unique_id   TEXT NOT NULL,
    nickname    TEXT NOT NULL,
    avatar      TEXT,
    verified    INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS items (
    id            TEXT PRIMARY KEY,
    description   TEXT NOT NULL,
    create_time   INTEGER,
    author_id     TEXT REFERENCES authors(id),
    duration_secs INTEGER NOT NULL DEFAULT 0,
    cover         TEXT,
    play_url      TEXT,
    digg_count    INTEGER NOT NULL DEFAULT 0,
    play_count    INTEGER NOT NULL DEFAULT 0,
    raw_json      TEXT,
    fetched_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS items_author_idx ON items(author_id);

CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

const SCHEMA_V2: &str = r#"
CREATE TABLE IF NOT EXISTS assets (
    url_hash     TEXT PRIMARY KEY,
    url          TEXT NOT NULL,
    kind         TEXT NOT NULL,
    content_type TEXT,
    bytes        BLOB NOT NULL,
    byte_len     INTEGER NOT NULL,
    fetched_at   INTEGER NOT NULL,
    expires_at   INTEGER
);

CREATE INDEX IF NOT EXISTS assets_kind_idx ON assets(kind);
"#;

const SCHEMA_V3: &str = r#"
CREATE TABLE IF NOT EXISTS media_cache (
    key          TEXT PRIMARY KEY,
    item_id      TEXT NOT NULL,
    url_host     TEXT NOT NULL,
    url_path     TEXT NOT NULL,
    bytes        INTEGER NOT NULL,
    fetched_at   INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS media_cache_lru_idx ON media_cache(last_used_at);
"#;

const SCHEMA_V4: &str = r#"
CREATE TABLE IF NOT EXISTS library_items (
    id             TEXT PRIMARY KEY,
    author_handle  TEXT NOT NULL,
    author_name    TEXT NOT NULL,
    caption        TEXT NOT NULL,
    hashtags       TEXT NOT NULL DEFAULT '',
    music          TEXT,
    likes          INTEGER NOT NULL DEFAULT 0,
    comments       INTEGER NOT NULL DEFAULT 0,
    shares         INTEGER NOT NULL DEFAULT 0,
    plays          INTEGER NOT NULL DEFAULT 0,
    duration_s     INTEGER NOT NULL DEFAULT 0,
    width          INTEGER NOT NULL DEFAULT 0,
    height         INTEGER NOT NULL DEFAULT 0,
    published      TEXT,
    liked          INTEGER NOT NULL DEFAULT 0,
    bookmarked     INTEGER NOT NULL DEFAULT 0,
    saved_at       INTEGER,
    last_viewed_at INTEGER,
    cached_at      INTEGER,
    view_count     INTEGER NOT NULL DEFAULT 0,
    search_text    TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS library_items_bookmarked_idx ON library_items(bookmarked);
CREATE INDEX IF NOT EXISTS library_items_liked_idx ON library_items(liked);
CREATE INDEX IF NOT EXISTS library_items_viewed_idx ON library_items(last_viewed_at);
"#;

const SCHEMA_V5: &str = r#"
CREATE TABLE IF NOT EXISTS session_cookies (
    name       TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    domain     TEXT NOT NULL,
    path       TEXT NOT NULL DEFAULT '/',
    secure     INTEGER NOT NULL DEFAULT 1,
    http_only  INTEGER NOT NULL DEFAULT 0,
    expires_at INTEGER
);
"#;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("schema version {found} is newer than this build ({expected})")]
    SchemaVersion { found: i64, expected: i64 },
    #[error("media cache key is not {MEDIA_CACHE_KEY_LEN} lowercase hex characters")]
    InvalidCacheKey,
    #[error("media is {size} bytes, larger than the {budget}-byte cache budget")]
    MediaTooLarge { size: u64, budget: u64 },
    #[error("media is empty and was not cached")]
    EmptyMedia,
}

/// A row in `authors`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorRecord {
    pub id: String,
    pub unique_id: String,
    pub nickname: String,
    pub avatar: Option<String>,
    pub verified: bool,
}

/// A row in `items`. This is a summary, not the full wire object; `raw_json`
/// keeps the payload for future re-parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRecord {
    pub id: String,
    pub description: String,
    pub create_time: Option<u64>,
    pub author: AuthorRecord,
    pub duration_secs: u32,
    pub cover: Option<String>,
    pub play_url: Option<String>,
    pub digg_count: u64,
    pub play_count: u64,
    pub raw_json: Option<String>,
}

/// A row in `assets`: fetched bytes (e.g. a cover thumbnail) keyed by the
/// SHA-256 hex of the source URL. The bytes are public media, never a
/// credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetRecord {
    pub url_hash: String,
    pub url: String,
    pub kind: String,
    pub content_type: Option<String>,
    pub bytes: Vec<u8>,
    pub fetched_at: u64,
    pub expires_at: Option<u64>,
}

/// A row in `media_cache`. The bytes are **not** in SQLite: `path` is derived
/// from `key` and the cache root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaEntryRecord {
    pub key: String,
    pub item_id: String,
    pub url_host: String,
    pub url_path: String,
    pub bytes: u64,
    pub fetched_at: u64,
    pub last_used_at: u64,
}

/// A media file resolved from [`MediaCache::get`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedMedia {
    pub key: String,
    pub item_id: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub last_used_at: u64,
}

/// Current cache occupancy. `budget` is the configured disk cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaCacheUsage {
    pub entries: u64,
    pub bytes: u64,
    pub budget: u64,
}

/// A local-only library snapshot row: the card metadata plus the user's local
/// flags and timestamps. It never carries a credential, session or server id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryItemRecord {
    pub id: String,
    pub author_handle: String,
    pub author_name: String,
    pub caption: String,
    pub hashtags: Vec<String>,
    pub music: Option<String>,
    pub likes: u64,
    pub comments: u64,
    pub shares: u64,
    pub plays: u64,
    pub duration_s: u32,
    pub width: u32,
    pub height: u32,
    pub published: Option<String>,
    pub liked: bool,
    pub bookmarked: bool,
    pub saved_at: Option<u64>,
    pub last_viewed_at: Option<u64>,
    pub cached_at: Option<u64>,
    pub view_count: u64,
}

const LIBRARY_COLUMNS: &str = "id, author_handle, author_name, caption, hashtags, music, \
     likes, comments, shares, plays, duration_s, width, height, published, liked, bookmarked, \
     saved_at, last_viewed_at, cached_at, view_count";

const HASHTAG_SEPARATOR: char = '\u{1f}';

/// One authenticated-session cookie persisted by the isolated WebView login.
/// This is the only credential-shaped row in the database; it is never attached
/// to CDN or third-party hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub expires_at: Option<u64>,
}

/// The database handle. One connection per process in Phase 0.
pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// Apply migrations. Idempotent; a newer database is refused rather than
    /// silently downgraded.
    pub fn migrate(&mut self) -> Result<i64, StoreError> {
        let current: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if current > SCHEMA_VERSION {
            return Err(StoreError::SchemaVersion {
                found: current,
                expected: SCHEMA_VERSION,
            });
        }
        if current < 1 {
            self.conn.execute_batch(SCHEMA_V1)?;
        }
        if current < 2 {
            self.conn.execute_batch(SCHEMA_V2)?;
        }
        if current < 3 {
            self.conn.execute_batch(SCHEMA_V3)?;
        }
        if current < 4 {
            self.conn.execute_batch(SCHEMA_V4)?;
        }
        if current < 5 {
            self.conn.execute_batch(SCHEMA_V5)?;
        }
        if current < SCHEMA_VERSION {
            self.conn
                .execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        }
        Ok(SCHEMA_VERSION)
    }

    pub fn schema_version(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    /// Insert or replace one item and its author in a single transaction.
    pub fn upsert_item(&mut self, item: &ItemRecord, fetched_at: u64) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        upsert_on(&tx, item, fetched_at)?;
        tx.commit()?;
        Ok(())
    }

    /// Insert or replace many items in one transaction. Returns the input count.
    pub fn upsert_items(
        &mut self,
        items: &[ItemRecord],
        fetched_at: u64,
    ) -> Result<usize, StoreError> {
        let tx = self.conn.transaction()?;
        for item in items {
            upsert_on(&tx, item, fetched_at)?;
        }
        tx.commit()?;
        Ok(items.len())
    }

    pub fn item(&self, id: &str) -> Result<Option<ItemRecord>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT i.id, i.description, i.create_time, i.author_id, i.duration_secs,
                        i.cover, i.play_url, i.digg_count, i.play_count, i.raw_json,
                        a.unique_id, a.nickname, a.avatar, a.verified
                 FROM items i LEFT JOIN authors a ON a.id = i.author_id
                 WHERE i.id = ?1",
                [id],
                |row| {
                    Ok(ItemRecord {
                        id: row.get(0)?,
                        description: row.get(1)?,
                        create_time: row
                            .get::<_, Option<i64>>(2)?
                            .map(|value| value.max(0) as u64),
                        author: AuthorRecord {
                            id: row.get(3)?,
                            unique_id: row.get(10).unwrap_or_default(),
                            nickname: row.get(11).unwrap_or_default(),
                            avatar: row.get(12)?,
                            verified: row.get::<_, i64>(13).unwrap_or(0) != 0,
                        },
                        duration_secs: row.get(4)?,
                        cover: row.get(5)?,
                        play_url: row.get(6)?,
                        digg_count: row.get::<_, i64>(7)?.max(0) as u64,
                        play_count: row.get::<_, i64>(8)?.max(0) as u64,
                        raw_json: row.get(9)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn count_items(&self) -> Result<u64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM items", [], |row| row.get::<_, i64>(0))?
            as u64)
    }

    pub fn count_authors(&self) -> Result<u64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM authors", [], |row| {
                row.get::<_, i64>(0)
            })? as u64)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// Insert or replace one authenticated-session cookie by name.
    pub fn put_session_cookie(&self, cookie: &SessionCookie) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO session_cookies(name, value, domain, path, secure, http_only, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(name) DO UPDATE SET
                 value = excluded.value,
                 domain = excluded.domain,
                 path = excluded.path,
                 secure = excluded.secure,
                 http_only = excluded.http_only,
                 expires_at = excluded.expires_at",
            params![
                cookie.name,
                cookie.value,
                cookie.domain,
                cookie.path,
                if cookie.secure { 1_i64 } else { 0_i64 },
                if cookie.http_only { 1_i64 } else { 0_i64 },
                cookie.expires_at.map(|value| value as i64),
            ],
        )?;
        Ok(())
    }

    /// Replace the whole authenticated-session cookie set in one transaction.
    pub fn put_session_cookies(&mut self, cookies: &[SessionCookie]) -> Result<usize, StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM session_cookies", [])?;
        for cookie in cookies {
            tx.execute(
                "INSERT INTO session_cookies(name, value, domain, path, secure, http_only, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(name) DO UPDATE SET
                     value = excluded.value,
                     domain = excluded.domain,
                     path = excluded.path,
                     secure = excluded.secure,
                     http_only = excluded.http_only,
                     expires_at = excluded.expires_at",
                params![
                    cookie.name,
                    cookie.value,
                    cookie.domain,
                    cookie.path,
                    if cookie.secure { 1_i64 } else { 0_i64 },
                    if cookie.http_only { 1_i64 } else { 0_i64 },
                    cookie.expires_at.map(|value| value as i64),
                ],
            )?;
        }
        tx.commit()?;
        Ok(cookies.len())
    }

    pub fn session_cookies(&self) -> Result<Vec<SessionCookie>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT name, value, domain, path, secure, http_only, expires_at
             FROM session_cookies ORDER BY name ASC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(SessionCookie {
                name: row.get(0)?,
                value: row.get(1)?,
                domain: row.get(2)?,
                path: row.get(3)?,
                secure: row.get::<_, i64>(4)? != 0,
                http_only: row.get::<_, i64>(5)? != 0,
                expires_at: row
                    .get::<_, Option<i64>>(6)?
                    .map(|value| value.max(0) as u64),
            })
        })?;
        let mut cookies = Vec::new();
        for row in rows {
            cookies.push(row?);
        }
        Ok(cookies)
    }

    /// The cookie header for `tiktok.com`, in the order stored.
    pub fn session_cookie_header(&self) -> Result<Option<String>, StoreError> {
        let cookies = self.session_cookies()?;
        if cookies.is_empty() {
            return Ok(None);
        }
        let header = cookies
            .iter()
            .map(|cookie| format!("{}={}", cookie.name, cookie.value))
            .collect::<Vec<_>>()
            .join("; ");
        Ok(Some(header))
    }

    pub fn count_session_cookies(&self) -> Result<u64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM session_cookies", [], |row| {
                row.get::<_, i64>(0)
            })? as u64)
    }

    /// Remove every persisted session cookie. Returns the number of rows.
    pub fn clear_session_cookies(&mut self) -> Result<u64, StoreError> {
        Ok(self.conn.execute("DELETE FROM session_cookies", [])? as u64)
    }

    /// Insert or replace one cached asset.
    pub fn put_asset(&self, asset: &AssetRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO assets(url_hash, url, kind, content_type, bytes, byte_len, fetched_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(url_hash) DO UPDATE SET
                 url = excluded.url,
                 kind = excluded.kind,
                 content_type = excluded.content_type,
                 bytes = excluded.bytes,
                 byte_len = excluded.byte_len,
                 fetched_at = excluded.fetched_at,
                 expires_at = excluded.expires_at",
            params![
                asset.url_hash,
                asset.url,
                asset.kind,
                asset.content_type,
                asset.bytes,
                asset.bytes.len() as i64,
                asset.fetched_at as i64,
                asset.expires_at.map(|value| value as i64),
            ],
        )?;
        Ok(())
    }

    pub fn get_asset(&self, url_hash: &str) -> Result<Option<AssetRecord>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT url_hash, url, kind, content_type, bytes, fetched_at, expires_at
                 FROM assets WHERE url_hash = ?1",
                [url_hash],
                |row| {
                    Ok(AssetRecord {
                        url_hash: row.get(0)?,
                        url: row.get(1)?,
                        kind: row.get(2)?,
                        content_type: row.get(3)?,
                        bytes: row.get(4)?,
                        fetched_at: row.get::<_, i64>(5)?.max(0) as u64,
                        expires_at: row
                            .get::<_, Option<i64>>(6)?
                            .map(|value| value.max(0) as u64),
                    })
                },
            )
            .optional()?)
    }

    pub fn count_assets(&self) -> Result<u64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM assets", [], |row| {
                row.get::<_, i64>(0)
            })? as u64)
    }

    /// Insert or replace one media-cache index row.
    pub fn put_media_entry(&self, entry: &MediaEntryRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO media_cache(key, item_id, url_host, url_path, bytes, fetched_at, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(key) DO UPDATE SET
                 item_id = excluded.item_id,
                 url_host = excluded.url_host,
                 url_path = excluded.url_path,
                 bytes = excluded.bytes,
                 fetched_at = excluded.fetched_at,
                 last_used_at = excluded.last_used_at",
            params![
                entry.key,
                entry.item_id,
                entry.url_host,
                entry.url_path,
                entry.bytes as i64,
                entry.fetched_at as i64,
                entry.last_used_at as i64,
            ],
        )?;
        Ok(())
    }

    pub fn media_entry(&self, key: &str) -> Result<Option<MediaEntryRecord>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT key, item_id, url_host, url_path, bytes, fetched_at, last_used_at
                 FROM media_cache WHERE key = ?1",
                [key],
                media_entry_from_row,
            )
            .optional()?)
    }

    /// Mark one entry as used. Returns false when the key is absent.
    pub fn touch_media_entry(&self, key: &str, last_used_at: u64) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE media_cache SET last_used_at = ?2 WHERE key = ?1",
            params![key, last_used_at as i64],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_media_entry(&self, key: &str) -> Result<bool, StoreError> {
        let changed = self
            .conn
            .execute("DELETE FROM media_cache WHERE key = ?1", [key])?;
        Ok(changed > 0)
    }

    /// Every entry, least-recently used first.
    pub fn media_entries_lru(&self) -> Result<Vec<MediaEntryRecord>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT key, item_id, url_host, url_path, bytes, fetched_at, last_used_at
             FROM media_cache ORDER BY last_used_at ASC, key ASC",
        )?;
        let rows = statement.query_map([], media_entry_from_row)?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row?);
        }
        Ok(entries)
    }

    /// `(entries, bytes)` for the media cache.
    pub fn media_usage(&self) -> Result<(u64, u64), StoreError> {
        let (entries, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM media_cache",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok((entries.max(0) as u64, bytes.max(0) as u64))
    }

    pub fn count_media_entries(&self) -> Result<u64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM media_cache", [], |row| {
                row.get::<_, i64>(0)
            })? as u64)
    }

    /// Remove every index row. Returns the number of rows that existed.
    pub fn clear_media_entries(&mut self) -> Result<u64, StoreError> {
        let changed = self.conn.execute("DELETE FROM media_cache", [])?;
        Ok(changed as u64)
    }

    /// Insert or update the metadata snapshot of one local library item. Existing
    /// local flags, timestamps and view counts are preserved across a refresh;
    /// only the card metadata and normalized search text change.
    pub fn upsert_library_snapshot(&mut self, item: &LibraryItemRecord) -> Result<(), StoreError> {
        let search_text = library_search_text(item);
        self.conn.execute(
            "INSERT INTO library_items(
                 id, author_handle, author_name, caption, hashtags, music, likes, comments,
                 shares, plays, duration_s, width, height, published, liked, bookmarked,
                 saved_at, last_viewed_at, cached_at, view_count, search_text
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                       ?17, ?18, ?19, ?20, ?21)
             ON CONFLICT(id) DO UPDATE SET
                 author_handle = excluded.author_handle,
                 author_name = excluded.author_name,
                 caption = excluded.caption,
                 hashtags = excluded.hashtags,
                 music = excluded.music,
                 likes = excluded.likes,
                 comments = excluded.comments,
                 shares = excluded.shares,
                 plays = excluded.plays,
                 duration_s = excluded.duration_s,
                 width = excluded.width,
                 height = excluded.height,
                 published = excluded.published,
                 search_text = excluded.search_text",
            params![
                item.id,
                item.author_handle,
                item.author_name,
                item.caption,
                encode_hashtags(&item.hashtags),
                item.music,
                item.likes as i64,
                item.comments as i64,
                item.shares as i64,
                item.plays as i64,
                i64::from(item.duration_s),
                i64::from(item.width),
                i64::from(item.height),
                item.published,
                if item.liked { 1_i64 } else { 0_i64 },
                if item.bookmarked { 1_i64 } else { 0_i64 },
                item.saved_at.map(|value| value as i64),
                item.last_viewed_at.map(|value| value as i64),
                item.cached_at.map(|value| value as i64),
                item.view_count as i64,
                search_text,
            ],
        )?;
        Ok(())
    }

    pub fn library_item(&self, id: &str) -> Result<Option<LibraryItemRecord>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {LIBRARY_COLUMNS} FROM library_items WHERE id = ?1"),
                [id],
                library_record_from_row,
            )
            .optional()?)
    }

    pub fn count_library_items(&self) -> Result<u64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM library_items", [], |row| {
                row.get::<_, i64>(0)
            })? as u64)
    }

    /// Every library row, most recently saved/viewed/cached first.
    pub fn all_library_items(&self) -> Result<Vec<LibraryItemRecord>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {LIBRARY_COLUMNS} FROM library_items
             ORDER BY COALESCE(saved_at, last_viewed_at, cached_at, 0) DESC, id ASC"
        ))?;
        let rows = statement.query_map([], library_record_from_row)?;
        collect_library_rows(rows)
    }

    /// Locally bookmarked items, most recently saved first.
    pub fn saved_library_items(&self) -> Result<Vec<LibraryItemRecord>, StoreError> {
        self.library_items_where(
            "bookmarked = 1",
            "ORDER BY COALESCE(saved_at, 0) DESC, id ASC",
        )
    }

    /// Locally liked items, most recently saved first.
    pub fn liked_library_items(&self) -> Result<Vec<LibraryItemRecord>, StoreError> {
        self.library_items_where("liked = 1", "ORDER BY COALESCE(saved_at, 0) DESC, id ASC")
    }

    /// Watch history, most recently viewed first.
    pub fn history_library_items(&self) -> Result<Vec<LibraryItemRecord>, StoreError> {
        self.library_items_where(
            "last_viewed_at IS NOT NULL OR view_count > 0",
            "ORDER BY COALESCE(last_viewed_at, 0) DESC, id ASC",
        )
    }

    fn library_items_where(
        &self,
        filter: &str,
        order: &str,
    ) -> Result<Vec<LibraryItemRecord>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {LIBRARY_COLUMNS} FROM library_items WHERE {filter} {order}"
        ))?;
        let rows = statement.query_map([], library_record_from_row)?;
        collect_library_rows(rows)
    }

    /// Local full-text search over the snapshot (`caption`, author, hashtags,
    /// music), normalized for Vietnamese diacritics. Every whitespace token must
    /// match. LIKE wildcards in the query are escaped and matched literally.
    pub fn search_library(&self, query: &str) -> Result<Vec<LibraryItemRecord>, StoreError> {
        let normalized = normalize_library_text(query);
        let patterns: Vec<String> = normalized
            .split_whitespace()
            .map(|token| format!("%{}%", escape_like(token)))
            .collect();
        if patterns.is_empty() {
            return self.all_library_items();
        }
        let clauses = std::iter::repeat_n("search_text LIKE ? ESCAPE '\\'", patterns.len())
            .collect::<Vec<_>>()
            .join(" AND ");
        let mut statement = self.conn.prepare(&format!(
            "SELECT {LIBRARY_COLUMNS} FROM library_items WHERE {clauses}
             ORDER BY COALESCE(saved_at, last_viewed_at, cached_at, 0) DESC, id ASC"
        ))?;
        let rows = statement.query_map(
            rusqlite::params_from_iter(patterns.iter()),
            library_record_from_row,
        )?;
        collect_library_rows(rows)
    }

    /// Set or clear the local like flag on an existing row. Liking stamps
    /// `saved_at` once; removing the last flag prunes a row with no other trace.
    pub fn set_library_liked(
        &mut self,
        id: &str,
        liked: bool,
        now: u64,
    ) -> Result<bool, StoreError> {
        self.set_library_flag("liked", id, liked, now)
    }

    /// Set or clear the local bookmark flag on an existing row.
    pub fn set_library_bookmarked(
        &mut self,
        id: &str,
        bookmarked: bool,
        now: u64,
    ) -> Result<bool, StoreError> {
        self.set_library_flag("bookmarked", id, bookmarked, now)
    }

    fn set_library_flag(
        &mut self,
        column: &str,
        id: &str,
        enabled: bool,
        now: u64,
    ) -> Result<bool, StoreError> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM library_items WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
        if enabled {
            self.conn.execute(
                &format!(
                    "UPDATE library_items
                     SET {column} = 1, saved_at = COALESCE(saved_at, ?2)
                     WHERE id = ?1"
                ),
                params![id, now as i64],
            )?;
        } else {
            self.conn.execute(
                &format!("UPDATE library_items SET {column} = 0 WHERE id = ?1"),
                [id],
            )?;
            self.conn.execute(
                "UPDATE library_items SET saved_at = NULL
                 WHERE id = ?1 AND liked = 0 AND bookmarked = 0",
                [id],
            )?;
            self.prune_library_row(id)?;
        }
        Ok(true)
    }

    /// Record one watch-history view for an existing row.
    pub fn increment_library_view(&mut self, id: &str, now: u64) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE library_items
             SET view_count = view_count + 1, last_viewed_at = ?2
             WHERE id = ?1",
            params![id, now as i64],
        )?;
        Ok(changed > 0)
    }

    /// Mark that this item's media bytes are in the local disk cache.
    pub fn mark_library_cached(&mut self, id: &str, now: u64) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE library_items SET cached_at = COALESCE(cached_at, ?2) WHERE id = ?1",
            params![id, now as i64],
        )?;
        Ok(changed > 0)
    }

    /// Clear watch history while keeping likes, bookmarks and cache markers.
    /// Returns how many rows had history before the clear.
    pub fn clear_library_history(&mut self) -> Result<u64, StoreError> {
        let cleared = self.conn.execute(
            "UPDATE library_items
             SET last_viewed_at = NULL, view_count = 0
             WHERE last_viewed_at IS NOT NULL OR view_count > 0",
            [],
        )? as u64;
        self.conn.execute(
            "DELETE FROM library_items
             WHERE liked = 0 AND bookmarked = 0 AND saved_at IS NULL
               AND last_viewed_at IS NULL AND cached_at IS NULL AND view_count = 0",
            [],
        )?;
        Ok(cleared)
    }

    fn prune_library_row(&self, id: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM library_items
             WHERE id = ?1 AND liked = 0 AND bookmarked = 0 AND saved_at IS NULL
               AND last_viewed_at IS NULL AND cached_at IS NULL AND view_count = 0",
            [id],
        )?;
        Ok(())
    }

    /// Column names of a table. `table` is a trusted literal (tests only).
    pub fn columns(&self, table: &str) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
        let mut columns = Vec::new();
        for row in rows {
            columns.push(row?);
        }
        Ok(columns)
    }
}

fn media_entry_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaEntryRecord> {
    Ok(MediaEntryRecord {
        key: row.get(0)?,
        item_id: row.get(1)?,
        url_host: row.get(2)?,
        url_path: row.get(3)?,
        bytes: row.get::<_, i64>(4)?.max(0) as u64,
        fetched_at: row.get::<_, i64>(5)?.max(0) as u64,
        last_used_at: row.get::<_, i64>(6)?.max(0) as u64,
    })
}

fn encode_hashtags(tags: &[String]) -> String {
    tags.iter()
        .filter(|tag| !tag.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(&HASHTAG_SEPARATOR.to_string())
}

fn decode_hashtags(raw: &str) -> Vec<String> {
    raw.split(HASHTAG_SEPARATOR)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn library_record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LibraryItemRecord> {
    let hashtags: String = row.get(4)?;
    Ok(LibraryItemRecord {
        id: row.get(0)?,
        author_handle: row.get(1)?,
        author_name: row.get(2)?,
        caption: row.get(3)?,
        hashtags: decode_hashtags(&hashtags),
        music: row.get(5)?,
        likes: row.get::<_, i64>(6)?.max(0) as u64,
        comments: row.get::<_, i64>(7)?.max(0) as u64,
        shares: row.get::<_, i64>(8)?.max(0) as u64,
        plays: row.get::<_, i64>(9)?.max(0) as u64,
        duration_s: row.get::<_, i64>(10)?.clamp(0, i64::from(u32::MAX)) as u32,
        width: row.get::<_, i64>(11)?.clamp(0, i64::from(u32::MAX)) as u32,
        height: row.get::<_, i64>(12)?.clamp(0, i64::from(u32::MAX)) as u32,
        published: row.get(13)?,
        liked: row.get::<_, i64>(14)? != 0,
        bookmarked: row.get::<_, i64>(15)? != 0,
        saved_at: row
            .get::<_, Option<i64>>(16)?
            .map(|value| value.max(0) as u64),
        last_viewed_at: row
            .get::<_, Option<i64>>(17)?
            .map(|value| value.max(0) as u64),
        cached_at: row
            .get::<_, Option<i64>>(18)?
            .map(|value| value.max(0) as u64),
        view_count: row.get::<_, i64>(19)?.max(0) as u64,
    })
}

fn collect_library_rows<I>(rows: I) -> Result<Vec<LibraryItemRecord>, StoreError>
where
    I: Iterator<Item = rusqlite::Result<LibraryItemRecord>>,
{
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

fn library_search_text(item: &LibraryItemRecord) -> String {
    let joined = format!(
        "{} @{} {} {} {}",
        item.caption,
        item.author_handle,
        item.author_name,
        item.hashtags.join(" "),
        item.music.as_deref().unwrap_or(""),
    );
    normalize_library_text(&joined)
}

fn escape_like(token: &str) -> String {
    let mut escaped = String::with_capacity(token.len());
    for ch in token.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Normalize text for local library search: lowercase, fold Vietnamese (and
/// common Latin) diacritics, turn punctuation into spaces and collapse runs.
pub fn normalize_library_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.to_lowercase().chars() {
        if is_combining_mark(ch) {
            continue;
        }
        let folded = fold_latin(ch);
        if folded.is_alphanumeric() {
            out.push(folded);
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_combining_mark(ch: char) -> bool {
    ('\u{0300}'..='\u{036f}').contains(&ch)
}

fn fold_latin(ch: char) -> char {
    match ch {
        'à' | 'á' | 'ạ' | 'ả' | 'ã' | 'â' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ă' | 'ằ' | 'ắ' | 'ặ'
        | 'ẳ' | 'ẵ' | 'ä' | 'å' => 'a',
        'è' | 'é' | 'ẹ' | 'ẻ' | 'ẽ' | 'ê' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ' | 'ë' => {
            'e'
        }
        'ì' | 'í' | 'ị' | 'ỉ' | 'ĩ' | 'ï' => 'i',
        'ò' | 'ó' | 'ọ' | 'ỏ' | 'õ' | 'ô' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ơ' | 'ờ' | 'ớ' | 'ợ'
        | 'ở' | 'ỡ' | 'ö' => 'o',
        'ù' | 'ú' | 'ụ' | 'ủ' | 'ũ' | 'ư' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ' | 'ü' => {
            'u'
        }
        'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
        'đ' => 'd',
        'ç' => 'c',
        'ñ' => 'n',
        other => other,
    }
}

/// True only for a 64-character lowercase hex key.
pub fn is_media_cache_key(key: &str) -> bool {
    key.len() == MEDIA_CACHE_KEY_LEN
        && key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// One atomic cache write. The bytes are supplied separately so the metadata
/// stays small and clippy does not see an eight-argument constructor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaWrite<'a> {
    pub key: &'a str,
    pub item_id: &'a str,
    pub url_host: &'a str,
    pub url_path: &'a str,
    pub fetched_at: u64,
    pub last_used_at: u64,
}

/// Bounded, least-recently-used media store: one SQLite index row and one
/// atomically-written file per entry.
///
/// `get` touches `last_used_at`; `put` evicts oldest entries until the byte
/// budget holds. `clear` removes rows, files and any orphaned partial files.
pub struct MediaCache {
    store: Store,
    root: PathBuf,
    budget: u64,
}

impl MediaCache {
    /// Open (or create) the index at `database` and the blobs under `root`.
    pub fn open(
        database: impl AsRef<Path>,
        root: impl AsRef<Path>,
        budget: u64,
    ) -> Result<Self, StoreError> {
        let store = Store::open(database)?;
        Self::from_store(store, root, budget)
    }

    /// Tests only: an in-memory index with a real blob directory.
    pub fn open_in_memory(root: impl AsRef<Path>, budget: u64) -> Result<Self, StoreError> {
        let store = Store::open_in_memory()?;
        Self::from_store(store, root, budget)
    }

    /// Reuse an already-open [`Store`] (the application opens one connection at
    /// the app-data database and one here).
    pub fn from_store(
        store: Store,
        root: impl AsRef<Path>,
        budget: u64,
    ) -> Result<Self, StoreError> {
        let root = root.as_ref().to_path_buf();
        std::fs::create_dir_all(&root)?;
        let cache = Self {
            store,
            root,
            budget,
        };
        cache.sweep_partials();
        Ok(cache)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The validated file path for a cache key.
    pub fn path_for(&self, key: &str) -> Result<PathBuf, StoreError> {
        if !is_media_cache_key(key) {
            return Err(StoreError::InvalidCacheKey);
        }
        Ok(self.root.join(format!("{key}.mp4")))
    }

    fn temp_path(&self, key: &str) -> PathBuf {
        self.root.join(format!("{key}.part"))
    }

    fn sweep_partials(&self) {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("part") {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Look up a byte-verified cache entry and touch its LRU clock. A missing or
    /// truncated file removes the index row rather than serving bad media.
    pub fn get(&self, key: &str, now: u64) -> Result<Option<CachedMedia>, StoreError> {
        let path = self.path_for(key)?;
        let Some(entry) = self.store.media_entry(key)? else {
            return Ok(None);
        };
        let on_disk = std::fs::metadata(&path).ok().map(|meta| meta.len());
        if on_disk != Some(entry.bytes) {
            let _ = std::fs::remove_file(&path);
            let _ = self.store.delete_media_entry(key);
            return Ok(None);
        }
        self.store.touch_media_entry(key, now)?;
        Ok(Some(CachedMedia {
            key: entry.key,
            item_id: entry.item_id,
            path,
            bytes: entry.bytes,
            last_used_at: now.max(entry.last_used_at),
        }))
    }

    /// Write one media file atomically, insert its index row, then evict until
    /// the budget holds. `keep` protects the just-written key from eviction when
    /// several entries share a clock value.
    pub fn put(&mut self, write: MediaWrite<'_>, bytes: &[u8]) -> Result<CachedMedia, StoreError> {
        let key = write.key;
        let path = self.path_for(key)?;
        if bytes.is_empty() {
            return Err(StoreError::EmptyMedia);
        }
        let size = bytes.len() as u64;
        if size > self.budget {
            return Err(StoreError::MediaTooLarge {
                size,
                budget: self.budget,
            });
        }

        let temp = self.temp_path(key);
        let write_file = || -> std::io::Result<()> {
            use std::io::Write;
            let mut file = std::fs::File::create(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()
        };
        if let Err(error) = write_file() {
            let _ = std::fs::remove_file(&temp);
            return Err(error.into());
        }
        if let Err(error) = std::fs::rename(&temp, &path) {
            let _ = std::fs::remove_file(&temp);
            return Err(error.into());
        }

        self.store.put_media_entry(&MediaEntryRecord {
            key: key.to_owned(),
            item_id: write.item_id.to_owned(),
            url_host: write.url_host.to_owned(),
            url_path: write.url_path.to_owned(),
            bytes: size,
            fetched_at: write.fetched_at,
            last_used_at: write.last_used_at,
        })?;
        self.evict_to_budget(Some(key))?;

        Ok(CachedMedia {
            key: key.to_owned(),
            item_id: write.item_id.to_owned(),
            path,
            bytes: size,
            last_used_at: write.last_used_at,
        })
    }

    /// Evict least-recently-used entries until the byte budget holds.
    pub fn evict_to_budget(&mut self, keep: Option<&str>) -> Result<Vec<String>, StoreError> {
        let entries = self.store.media_entries_lru()?;
        let mut total: u64 = entries.iter().map(|entry| entry.bytes).sum();
        let mut removed = Vec::new();
        for entry in entries {
            if total <= self.budget {
                break;
            }
            if keep == Some(entry.key.as_str()) {
                continue;
            }
            self.remove_entry(&entry.key)?;
            total = total.saturating_sub(entry.bytes);
            removed.push(entry.key);
        }
        Ok(removed)
    }

    fn remove_entry(&self, key: &str) -> Result<bool, StoreError> {
        let path = self.path_for(key)?;
        let _ = std::fs::remove_file(path);
        self.store.delete_media_entry(key)
    }

    pub fn remove(&mut self, key: &str) -> Result<bool, StoreError> {
        self.remove_entry(key)
    }

    /// Remove every row, every media file and any orphaned partial file.
    /// Returns the number of index rows that existed.
    pub fn clear(&mut self) -> Result<u64, StoreError> {
        let rows = self.store.clear_media_entries()?;
        if let Ok(entries) = std::fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if matches!(
                    path.extension().and_then(|ext| ext.to_str()),
                    Some("mp4" | "part")
                ) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        Ok(rows)
    }

    pub fn usage(&self) -> Result<MediaCacheUsage, StoreError> {
        let (entries, bytes) = self.store.media_usage()?;
        Ok(MediaCacheUsage {
            entries,
            bytes,
            budget: self.budget,
        })
    }
}

fn upsert_on(conn: &Connection, item: &ItemRecord, fetched_at: u64) -> Result<(), StoreError> {
    let author = &item.author;
    conn.execute(
        "INSERT INTO authors(id, unique_id, nickname, avatar, verified)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET
             unique_id = excluded.unique_id,
             nickname = excluded.nickname,
             avatar = excluded.avatar,
             verified = excluded.verified",
        params![
            author.id,
            author.unique_id,
            author.nickname,
            author.avatar,
            if author.verified { 1_i64 } else { 0_i64 },
        ],
    )?;

    conn.execute(
        "INSERT INTO items(id, description, create_time, author_id, duration_secs, cover,
                           play_url, digg_count, play_count, raw_json, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET
             description = excluded.description,
             create_time = excluded.create_time,
             author_id = excluded.author_id,
             duration_secs = excluded.duration_secs,
             cover = excluded.cover,
             play_url = excluded.play_url,
             digg_count = excluded.digg_count,
             play_count = excluded.play_count,
             raw_json = excluded.raw_json,
             fetched_at = excluded.fetched_at",
        params![
            item.id,
            item.description,
            item.create_time.map(|value| value as i64),
            item.author.id,
            item.duration_secs,
            item.cover,
            item.play_url,
            item.digg_count as i64,
            item.play_count as i64,
            item.raw_json,
            fetched_at as i64,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn author(id: &str) -> AuthorRecord {
        AuthorRecord {
            id: id.to_owned(),
            unique_id: format!("user{id}"),
            nickname: format!("User {id}"),
            avatar: None,
            verified: false,
        }
    }

    fn item(id: &str, author_id: &str) -> ItemRecord {
        ItemRecord {
            id: id.to_owned(),
            description: format!("item {id}"),
            create_time: Some(1_792_155_392),
            author: author(author_id),
            duration_secs: 6,
            cover: Some("https://example.invalid/cover.jpg".to_owned()),
            play_url: Some("https://example.invalid/video.mp4".to_owned()),
            digg_count: 10,
            play_count: 20,
            raw_json: Some("{}".to_owned()),
        }
    }

    #[test]
    fn migration_is_idempotent_and_versioned() {
        let mut store = Store::open_in_memory().expect("store");
        assert_eq!(store.schema_version().expect("version"), 5);
        store.migrate().expect("second migrate");
        assert_eq!(store.schema_version().expect("version"), 5);
        store.migrate().expect("third migrate");
        assert_eq!(store.schema_version().expect("version"), 5);
    }

    #[test]
    fn v1_databases_upgrade_to_v3_without_losing_items() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "tiktok-store-upgrade-{}-{unique}.sqlite",
            std::process::id()
        ));
        {
            let conn = Connection::open(&path).expect("raw open");
            conn.execute_batch(SCHEMA_V1).expect("v1 schema");
            conn.execute_batch("PRAGMA user_version = 1;")
                .expect("v1 ver");
            conn.execute(
                "INSERT INTO authors(id, unique_id, nickname, avatar, verified)
                 VALUES ('a', 'u', 'U', NULL, 0)",
                [],
            )
            .expect("author");
            conn.execute(
                "INSERT INTO items(id, description, author_id, fetched_at)
                 VALUES ('1', 'old item', 'a', 10)",
                [],
            )
            .expect("item");
        }
        let mut store = Store::open(&path).expect("reopen");
        assert_eq!(store.schema_version().expect("version"), 5);
        assert_eq!(store.count_items().expect("items"), 1);
        assert!(store.item("1").expect("get").is_some());
        assert_eq!(store.count_assets().expect("assets"), 0);
        assert_eq!(store.count_media_entries().expect("media"), 0);
        assert_eq!(store.count_library_items().expect("library"), 0);
        assert_eq!(store.count_session_cookies().expect("session cookies"), 0);
        let asset = asset("hash1", "https://example.invalid/a.jpg");
        store.put_asset(&asset).expect("put asset");
        assert_eq!(store.get_asset("hash1").expect("get"), Some(asset));
        store.migrate().expect("idempotent after upgrade");
        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
    }

    fn asset(hash: &str, url: &str) -> AssetRecord {
        AssetRecord {
            url_hash: hash.to_owned(),
            url: url.to_owned(),
            kind: "cover".to_owned(),
            content_type: Some("image/jpeg".to_owned()),
            bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
            fetched_at: 1_000,
            expires_at: Some(2_000),
        }
    }

    #[test]
    fn assets_round_trip_and_upsert_in_place() {
        let store = Store::open_in_memory().expect("store");
        assert_eq!(store.count_assets().expect("count"), 0);
        assert_eq!(store.get_asset("missing").expect("get"), None);
        let first = asset("h1", "https://example.invalid/a.jpg");
        store.put_asset(&first).expect("put");
        store.put_asset(&first).expect("idempotent put");
        assert_eq!(store.count_assets().expect("count"), 1);
        assert_eq!(store.get_asset("h1").expect("get"), Some(first.clone()));

        let mut changed = first;
        changed.kind = "avatar".to_owned();
        changed.content_type = None;
        changed.bytes = vec![1, 2, 3];
        changed.fetched_at = 5_000;
        changed.expires_at = None;
        store.put_asset(&changed).expect("replace");
        assert_eq!(store.count_assets().expect("count"), 1);
        assert_eq!(store.get_asset("h1").expect("get"), Some(changed));
    }

    #[test]
    fn items_and_authors_round_trip() {
        let mut store = Store::open_in_memory().expect("store");
        let first = item("1", "a");
        let second = item("2", "b");
        assert_eq!(
            store
                .upsert_items(&[first.clone(), second.clone()], 1_000)
                .expect("insert"),
            2
        );
        assert_eq!(store.count_items().expect("count"), 2);
        assert_eq!(store.count_authors().expect("authors"), 2);
        assert_eq!(store.item("1").expect("get"), Some(first));
        assert_eq!(store.item("2").expect("get"), Some(second));
        assert_eq!(store.item("missing").expect("get"), None);
    }

    #[test]
    fn upsert_updates_in_place_and_does_not_duplicate_authors() {
        let mut store = Store::open_in_memory().expect("store");
        store.upsert_item(&item("1", "a"), 1_000).expect("insert");
        let mut changed = item("1", "a");
        changed.description = "edited".to_owned();
        changed.digg_count = 99;
        store.upsert_item(&changed, 2_000).expect("update");
        assert_eq!(store.count_items().expect("count"), 1);
        assert_eq!(store.count_authors().expect("authors"), 1);
        let stored = store.item("1").expect("get").expect("present");
        assert_eq!(stored.description, "edited");
        assert_eq!(stored.digg_count, 99);
    }

    #[test]
    fn meta_round_trips() {
        let store = Store::open_in_memory().expect("store");
        assert_eq!(store.get_meta("k").expect("get"), None);
        store.set_meta("k", "v1").expect("set");
        store.set_meta("k", "v2").expect("set");
        assert_eq!(store.get_meta("k").expect("get").as_deref(), Some("v2"));
    }

    #[test]
    fn no_table_other_than_session_cookies_can_hold_a_credential() {
        let store = Store::open_in_memory().expect("store");
        let forbidden = [
            "cookie",
            "token",
            "session",
            "secret",
            "password",
            "credential",
        ];
        for table in [
            "items",
            "authors",
            "meta",
            "assets",
            "media_cache",
            "library_items",
        ] {
            for column in store.columns(table).expect("columns") {
                let lower = column.to_ascii_lowercase();
                for needle in forbidden {
                    assert!(
                        !lower.contains(needle),
                        "column {table}.{column} looks like a secret store"
                    );
                }
            }
        }
        let session_columns = store.columns("session_cookies").expect("session columns");
        assert_eq!(
            session_columns,
            vec![
                "name",
                "value",
                "domain",
                "path",
                "secure",
                "http_only",
                "expires_at"
            ]
        );
    }

    #[test]
    fn session_cookies_round_trip_replace_and_clear() {
        let mut store = Store::open_in_memory().expect("store");
        assert_eq!(store.session_cookie_header().expect("header"), None);
        let first = SessionCookie {
            name: "sessionid".to_owned(),
            value: "abc123".to_owned(),
            domain: ".tiktok.com".to_owned(),
            path: "/".to_owned(),
            secure: true,
            http_only: true,
            expires_at: Some(1_900_000_000),
        };
        let second = SessionCookie {
            name: "tt_csrf_token".to_owned(),
            value: "csrf".to_owned(),
            domain: ".tiktok.com".to_owned(),
            path: "/".to_owned(),
            secure: true,
            http_only: false,
            expires_at: None,
        };
        store.put_session_cookie(&first).expect("put one");
        assert_eq!(store.count_session_cookies().expect("count"), 1);
        assert_eq!(
            store.session_cookie_header().expect("header").as_deref(),
            Some("sessionid=abc123")
        );
        store
            .put_session_cookies(&[first.clone(), second.clone()])
            .expect("replace all");
        assert_eq!(store.count_session_cookies().expect("count"), 2);
        let loaded = store.session_cookies().expect("load");
        assert_eq!(loaded, vec![first.clone(), second.clone()]);
        assert_eq!(
            store.session_cookie_header().expect("header").as_deref(),
            Some("sessionid=abc123; tt_csrf_token=csrf")
        );

        let mut changed = first;
        changed.value = "rotated".to_owned();
        store.put_session_cookie(&changed).expect("update");
        let loaded = store.session_cookies().expect("load");
        assert_eq!(loaded[0], changed);
        assert_eq!(loaded.len(), 2);

        assert_eq!(store.clear_session_cookies().expect("clear"), 2);
        assert_eq!(store.count_session_cookies().expect("count"), 0);
        assert_eq!(store.session_cookie_header().expect("header"), None);
    }

    fn temp_root(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "tiktok-media-cache-{name}-{}-{unique}",
            std::process::id()
        ))
    }

    fn key(seed: char) -> String {
        seed.to_string().repeat(MEDIA_CACHE_KEY_LEN)
    }

    fn put(
        cache: &mut MediaCache,
        seed: char,
        bytes: &[u8],
        at: u64,
    ) -> Result<CachedMedia, StoreError> {
        let key = key(seed);
        cache.put(
            MediaWrite {
                key: &key,
                item_id: "item",
                url_host: "cdn",
                url_path: "/clip.mp4",
                fetched_at: at,
                last_used_at: at,
            },
            bytes,
        )
    }

    #[test]
    fn media_cache_round_trips_and_verifies_files() {
        let root = temp_root("roundtrip");
        let mut cache = MediaCache::open_in_memory(&root, 1_000).expect("cache");
        assert_eq!(cache.usage().expect("usage").entries, 0);
        assert_eq!(cache.get(&key('a'), 1).expect("miss"), None);

        let key_a = key('a');
        let stored = cache
            .put(
                MediaWrite {
                    key: &key_a,
                    item_id: "item-1",
                    url_host: "v19.tiktokcdn.com",
                    url_path: "/video.mp4",
                    fetched_at: 10,
                    last_used_at: 11,
                },
                &[1, 2, 3, 4],
            )
            .expect("put");
        assert_eq!(stored.bytes, 4);
        assert!(stored.path.is_file());
        assert_eq!(std::fs::read(&stored.path).expect("read"), vec![1, 2, 3, 4]);
        assert!(cache.path_for(&key('a')).expect("path").starts_with(&root));

        let usage = cache.usage().expect("usage");
        assert_eq!(usage.entries, 1);
        assert_eq!(usage.bytes, 4);
        assert_eq!(usage.budget, 1_000);

        let hit = cache.get(&key('a'), 20).expect("hit").expect("present");
        assert_eq!(hit.item_id, "item-1");
        assert_eq!(hit.last_used_at, 20);
        assert_eq!(hit.bytes, 4);

        let entry = cache
            .store()
            .media_entry(&key('a'))
            .expect("row")
            .expect("present");
        assert_eq!(entry.url_host, "v19.tiktokcdn.com");
        assert_eq!(entry.url_path, "/video.mp4");
        assert_eq!(entry.fetched_at, 10);
        assert_eq!(entry.last_used_at, 20);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn media_cache_evicts_least_recently_used_to_the_budget() {
        let root = temp_root("lru");
        let mut cache = MediaCache::open_in_memory(&root, 100).expect("cache");
        put(&mut cache, 'a', &[0; 60], 1).expect("a");
        put(&mut cache, 'b', &[0; 50], 2).expect("b");
        // 110 > 100: the oldest entry (a) goes, b stays.
        let usage = cache.usage().expect("usage");
        assert_eq!(usage.entries, 1);
        assert_eq!(usage.bytes, 50);
        assert!(cache.get(&key('a'), 3).expect("a").is_none());
        assert!(cache.get(&key('b'), 3).expect("b").is_some());
        assert!(!cache.path_for(&key('a')).expect("path").exists());

        // Touching b moves it to the front of the LRU order.
        put(&mut cache, 'c', &[0; 40], 4).expect("c");
        assert_eq!(cache.usage().expect("usage").entries, 2);
        assert!(cache.get(&key('c'), 5).expect("c").is_some());
        assert!(cache.get(&key('b'), 5).expect("b").is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn media_cache_get_touches_lru_order() {
        let root = temp_root("touch");
        let mut cache = MediaCache::open_in_memory(&root, 100).expect("cache");
        put(&mut cache, 'a', &[0; 40], 1).expect("a");
        put(&mut cache, 'b', &[0; 40], 2).expect("b");
        assert!(cache.get(&key('a'), 3).expect("a").is_some());
        // a was used at 3, b at 2; adding c must evict b.
        put(&mut cache, 'c', &[0; 40], 4).expect("c");
        assert!(cache.get(&key('a'), 5).expect("a").is_some());
        assert!(cache.get(&key('c'), 5).expect("c").is_some());
        assert!(cache.get(&key('b'), 5).expect("b").is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn media_cache_clear_removes_rows_files_and_orphans() {
        let root = temp_root("clear");
        let mut cache = MediaCache::open_in_memory(&root, 1_000).expect("cache");
        let stored = put(&mut cache, 'a', &[7; 10], 1).expect("a");
        let orphan = root.join(format!("{}.mp4", key('b')));
        std::fs::write(&orphan, b"orphan").expect("orphan");
        let partial = root.join(format!("{}.part", key('c')));
        std::fs::write(&partial, b"partial").expect("partial");

        assert_eq!(cache.clear().expect("clear"), 1);
        assert_eq!(cache.usage().expect("usage").entries, 0);
        assert!(!stored.path.exists());
        assert!(!orphan.exists());
        assert!(!partial.exists());
        assert_eq!(cache.store().count_media_entries().expect("rows"), 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn media_cache_rejects_invalid_keys_and_oversized_media() {
        let root = temp_root("reject");
        let mut cache = MediaCache::open_in_memory(&root, 32).expect("cache");

        let bad_keys = vec![
            String::new(),
            "../escape".to_owned(),
            "a/b".to_owned(),
            "abc".to_owned(),
            "A".repeat(64),
            "g".repeat(64),
            "a".repeat(63),
        ];
        for bad in &bad_keys {
            let bad = bad.as_str();
            assert!(matches!(
                cache.put(
                    MediaWrite {
                        key: bad,
                        item_id: "x",
                        url_host: "cdn",
                        url_path: "/x.mp4",
                        fetched_at: 1,
                        last_used_at: 1,
                    },
                    &[0; 1]
                ),
                Err(StoreError::InvalidCacheKey)
            ));
            assert!(matches!(
                cache.path_for(bad),
                Err(StoreError::InvalidCacheKey)
            ));
        }

        assert!(matches!(
            put(&mut cache, 'a', &[], 1),
            Err(StoreError::EmptyMedia)
        ));
        assert!(matches!(
            put(&mut cache, 'a', &[0; 33], 1),
            Err(StoreError::MediaTooLarge {
                size: 33,
                budget: 32
            })
        ));
        assert!(!cache.path_for(&key('a')).expect("path").exists());
        assert_eq!(cache.usage().expect("usage").entries, 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn media_cache_drops_a_truncated_file_instead_of_serving_it() {
        let root = temp_root("truncated");
        let mut cache = MediaCache::open_in_memory(&root, 1_000).expect("cache");
        let stored = put(&mut cache, 'a', &[1, 2, 3, 4], 1).expect("a");
        std::fs::write(&stored.path, b"xy").expect("truncate");

        assert!(cache.get(&key('a'), 2).expect("get").is_none());
        assert_eq!(cache.usage().expect("usage").entries, 0);
        assert!(!stored.path.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    fn library_item(id: &str, caption: &str) -> LibraryItemRecord {
        LibraryItemRecord {
            id: id.to_owned(),
            author_handle: "alice".to_owned(),
            author_name: "Alice".to_owned(),
            caption: caption.to_owned(),
            hashtags: vec!["Pet".to_owned(), "VietNam".to_owned()],
            music: Some("original sound".to_owned()),
            likes: 1_200,
            comments: 34,
            shares: 5,
            plays: 9_000,
            duration_s: 6,
            width: 576,
            height: 1024,
            published: Some("12/08/2026".to_owned()),
            liked: false,
            bookmarked: false,
            saved_at: None,
            last_viewed_at: None,
            cached_at: None,
            view_count: 0,
        }
    }

    #[test]
    fn library_snapshot_upsert_preserves_flags_timestamps_and_counts() {
        let mut store = Store::open_in_memory().expect("store");
        assert_eq!(store.count_library_items().expect("count"), 0);
        assert!(
            !store
                .set_library_liked("missing", true, 10)
                .expect("missing")
        );
        assert!(
            !store
                .increment_library_view("missing", 10)
                .expect("missing view")
        );

        let mut first = library_item("1", "Xin chào Việt Nam");
        store.upsert_library_snapshot(&first).expect("insert");
        assert_eq!(store.count_library_items().expect("count"), 1);
        assert!(store.set_library_liked("1", true, 100).expect("like"));
        assert!(store.set_library_bookmarked("1", true, 110).expect("save"));
        assert!(store.increment_library_view("1", 120).expect("view"));
        assert!(store.mark_library_cached("1", 130).expect("cache"));

        first.caption = "Đã cập nhật nội dung".to_owned();
        first.likes = 99;
        first.hashtags = vec!["Mới".to_owned()];
        store.upsert_library_snapshot(&first).expect("refresh");
        let stored = store.library_item("1").expect("get").expect("row");
        assert_eq!(stored.caption, "Đã cập nhật nội dung");
        assert_eq!(stored.author_handle, "alice");
        assert_eq!(stored.hashtags, vec!["Mới".to_owned()]);
        assert_eq!(stored.music.as_deref(), Some("original sound"));
        assert_eq!(stored.likes, 99);
        assert_eq!(stored.duration_s, 6);
        assert_eq!(stored.width, 576);
        assert_eq!(stored.height, 1024);
        assert_eq!(stored.published.as_deref(), Some("12/08/2026"));
        assert!(stored.liked && stored.bookmarked);
        assert_eq!(stored.saved_at, Some(100));
        assert_eq!(stored.last_viewed_at, Some(120));
        assert_eq!(stored.cached_at, Some(130));
        assert_eq!(stored.view_count, 1);

        let mut second = library_item("2", "Chỉ thích rồi bỏ");
        second.id = "2".to_owned();
        store.upsert_library_snapshot(&second).expect("insert 2");
        assert!(store.set_library_liked("2", true, 200).expect("like 2"));
        assert!(store.set_library_liked("2", false, 210).expect("unlike 2"));
        assert_eq!(store.library_item("2").expect("get"), None);
        assert_eq!(store.count_library_items().expect("count"), 1);
    }

    #[test]
    fn library_lists_order_and_clear_history_keeps_saved_and_cached() {
        let mut store = Store::open_in_memory().expect("store");
        for id in ["1", "2", "3", "4"] {
            store
                .upsert_library_snapshot(&library_item(id, &format!("item {id}")))
                .expect("insert");
        }
        store.set_library_liked("1", true, 100).expect("like 1");
        store.increment_library_view("1", 400).expect("view 1");
        store
            .set_library_bookmarked("2", true, 200)
            .expect("save 2");
        store.mark_library_cached("2", 300).expect("cache 2");
        store.increment_library_view("3", 500).expect("view 3");
        store.set_library_liked("4", true, 50).expect("like 4");
        store.set_library_liked("4", false, 60).expect("unlike 4");

        let ids = |items: Vec<LibraryItemRecord>| {
            items.into_iter().map(|item| item.id).collect::<Vec<_>>()
        };
        assert_eq!(
            ids(store.saved_library_items().expect("saved")),
            vec!["2".to_owned()]
        );
        assert_eq!(
            ids(store.liked_library_items().expect("liked")),
            vec!["1".to_owned()]
        );
        assert_eq!(
            ids(store.history_library_items().expect("history")),
            vec!["3".to_owned(), "1".to_owned()]
        );
        assert_eq!(store.count_library_items().expect("count"), 3);

        assert_eq!(store.clear_library_history().expect("clear"), 2);
        assert!(store.history_library_items().expect("history").is_empty());
        assert_eq!(store.library_item("3").expect("get"), None);
        assert_eq!(store.count_library_items().expect("count"), 2);
        let one = store.library_item("1").expect("get").expect("liked");
        assert!(one.liked);
        assert_eq!(one.view_count, 0);
        assert_eq!(one.last_viewed_at, None);
        let two = store.library_item("2").expect("get").expect("saved");
        assert!(two.bookmarked);
        assert_eq!(two.cached_at, Some(300));

        store
            .set_library_bookmarked("2", false, 600)
            .expect("unsave 2");
        let two = store.library_item("2").expect("get").expect("cached");
        assert!(!two.bookmarked);
        assert_eq!(two.saved_at, None);
        assert_eq!(two.cached_at, Some(300));
        assert_eq!(store.clear_library_history().expect("empty clear"), 0);
    }

    #[test]
    fn library_search_folds_vietnamese_diacritics_and_matches_all_tokens() {
        let mut store = Store::open_in_memory().expect("store");
        store
            .upsert_library_snapshot(&library_item("1", "Mèo con dễ thương ngoài nắng #ĐángYêu"))
            .expect("insert 1");
        store
            .upsert_library_snapshot(&library_item("2", "Phở bò Hà Nội"))
            .expect("insert 2");
        store
            .upsert_library_snapshot(&library_item("3", "Ocean waves at sunset"))
            .expect("insert 3");

        let ids = |query: &str| {
            store
                .search_library(query)
                .expect("search")
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("meo"), vec!["1".to_owned()]);
        assert_eq!(ids("MÈO CON"), vec!["1".to_owned()]);
        assert_eq!(ids("de thuong nang dangyeu"), vec!["1".to_owned()]);
        assert_eq!(ids("pho bo"), vec!["2".to_owned()]);
        assert_eq!(ids("ha noi"), vec!["2".to_owned()]);
        assert_eq!(ids("meo, con!"), vec!["1".to_owned()]);
        assert_eq!(ids("meo pho"), Vec::<String>::new());
        assert_eq!(ids("OCEAN"), vec!["3".to_owned()]);
        assert_eq!(ids("").len(), 3);
        assert_eq!(ids("   ").len(), 3);
        assert_eq!(escape_like("50%_\\"), "50\\%\\_\\\\");
        assert_eq!(normalize_library_text("  ĐỒNG   Đội!  "), "dong doi");
    }
}

//! SQLite persistence and the bounded media cache index. Secrets never enter
//! this crate.
//!
//! Phase 0 stores what the read plane needs: authors, item summaries and a
//! small key/value table. There is deliberately **no** cookie, token, session
//! or keyring column, and a test asserts that.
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
/// the on-disk media-cache index (`media_cache`).
pub const SCHEMA_VERSION: i64 = 3;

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
        assert_eq!(store.schema_version().expect("version"), 3);
        store.migrate().expect("second migrate");
        assert_eq!(store.schema_version().expect("version"), 3);
        store.migrate().expect("third migrate");
        assert_eq!(store.schema_version().expect("version"), 3);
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
        assert_eq!(store.schema_version().expect("version"), 3);
        assert_eq!(store.count_items().expect("items"), 1);
        assert!(store.item("1").expect("get").is_some());
        assert_eq!(store.count_assets().expect("assets"), 0);
        assert_eq!(store.count_media_entries().expect("media"), 0);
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
    fn no_table_can_hold_a_credential() {
        let store = Store::open_in_memory().expect("store");
        let forbidden = [
            "cookie",
            "token",
            "session",
            "secret",
            "password",
            "credential",
        ];
        for table in ["items", "authors", "meta", "assets", "media_cache"] {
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
}

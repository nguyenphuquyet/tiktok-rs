//! SQLite persistence. Secrets never enter this crate.
//!
//! Phase 0 stores what the read plane needs: authors, item summaries and a
//! small key/value table. There is deliberately **no** cookie, token, session
//! or keyring column, and a test asserts that.
//!
//! Clocks are injected as `fetched_at` arguments. The store never calls
//! `SystemTime::now`, which keeps tests deterministic.

#![forbid(unsafe_code)]

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

/// Current schema version stored in `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 1;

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

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("schema version {found} is newer than this build ({expected})")]
    SchemaVersion { found: i64, expected: i64 },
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
        assert_eq!(store.schema_version().expect("version"), 1);
        store.migrate().expect("second migrate");
        assert_eq!(store.schema_version().expect("version"), 1);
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
        for table in ["items", "authors", "meta"] {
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
}

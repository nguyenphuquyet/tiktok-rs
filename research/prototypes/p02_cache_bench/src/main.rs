//! P02 — Feed-cache workload: SQLite (rusqlite, WAL) vs a JSON document.
//!
//! RESEARCH PROTOTYPE. Not product code.
//!
//! Question
//! --------
//! A native TikTok client must persist a few tens of thousands of feed/video
//! records locally so that scrolling back, resuming and offline browsing do not
//! re-fetch. ytm-rs stores everything as files (`app.ron`, JSON, image folders)
//! and has no database at all. Is that still adequate for a video feed, or does
//! it justify adding SQLite?
//!
//! Method
//! ------
//! 50,000 synthetic records shaped like a Display-API `Video Object` plus the
//! fields a feed needs (author, cover URL with query string, counters, cursor
//! key). Both stores are given the same three operations:
//!   * bulk insert / write of everything
//!   * cold load (open the store and answer the first page)
//!   * page queries (20 newest before a cursor) and per-author queries
//! Timings are medians over repeated runs; sizes are on-disk bytes.
//!
//! Caveat
//! ------
//! This measures local storage mechanics only. It says nothing about TikTok
//! APIs, and the record shape is *our* design, not a documented schema.

use std::time::{Duration, Instant};

use rusqlite::{params, Connection};

const N: usize = 50_000;
const PAGE: usize = 20;
const QUERIES: usize = 200;

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Rec {
    /// TikTok item id, 19 digits, kept as text: it exceeds 2^53 in JSON.
    id: String,
    author: String,
    desc: String,
    create_time_ms: i64,
    duration_s: i32,
    cover_url: String,
    like_count: i64,
    comment_count: i64,
    share_count: i64,
    view_count: i64,
    is_ad: bool,
    /// The cursor the server returned alongside this item.
    cursor: i64,
}

fn record(i: usize) -> Rec {
    // Realistic sizes: ~150-char descriptions, ~300-byte signed CDN URLs.
    let desc = "a".repeat(140 + i % 60);
    Rec {
        id: format!("7{:018}", 300_000_000_000_000_000u128 + i as u128),
        author: format!("author_{:04}", i % 5_000),
        desc,
        create_time_ms: 1_700_000_000_000 + i as i64 * 1_000,
        duration_s: 7 + (i % 180) as i32,
        cover_url: format!(
            "https://p16-sign.tiktokcdn.example/obj/tos-useast5-p-0068-tx/{:032x}~tplv-noop.image?x-expires=1700000000&x-signature={}",
            i,
            "Q".repeat(160)
        ),
        like_count: (i as i64 * 37) % 900_000,
        comment_count: (i as i64 * 11) % 4_000,
        share_count: (i as i64 * 3) % 900,
        view_count: (i as i64 * 991) % 9_000_000,
        is_ad: i % 23 == 0,
        cursor: 1_700_000_000_000 + i as i64 * 1_000,
    }
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn p99(mut v: Vec<Duration>) -> Duration {
    if v.is_empty() {
        return Duration::ZERO;
    }
    v.sort();
    v[(v.len() * 99 / 100).min(v.len() - 1)]
}

// ----------------------------------------------------------------------- SQLite

fn sqlite_bench(dir: &std::path::Path, recs: &[Rec]) -> (String, u64, Duration, Duration, Duration, Duration, Duration) {
    let path = dir.join("feed.db");
    let _ = std::fs::remove_file(&path);
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.pragma_update(None, "synchronous", "NORMAL").unwrap();
    db.execute_batch(
        "CREATE TABLE video (
            id TEXT PRIMARY KEY,
            author TEXT NOT NULL,
            descr TEXT NOT NULL,
            create_time_ms INTEGER NOT NULL,
            duration_s INTEGER NOT NULL,
            cover_url TEXT NOT NULL,
            like_count INTEGER, comment_count INTEGER, share_count INTEGER, view_count INTEGER,
            is_ad INTEGER NOT NULL, cursor INTEGER NOT NULL
         );
         CREATE INDEX video_time ON video(create_time_ms DESC);
         CREATE INDEX video_author ON video(author, create_time_ms DESC);",
    )
    .unwrap();

    let t = Instant::now();
    let tx = db.transaction().unwrap();
    {
        let mut st = tx
            .prepare("INSERT INTO video VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)")
            .unwrap();
        for r in recs {
            st.execute(params![
                r.id, r.author, r.desc, r.create_time_ms, r.duration_s, r.cover_url,
                r.like_count, r.comment_count, r.share_count, r.view_count, r.is_ad as i32, r.cursor
            ])
            .unwrap();
        }
    }
    tx.commit().unwrap();
    let write = t.elapsed();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();

    // Cold open: a new process would pay this.
    drop(db);
    let t = Instant::now();
    let db = Connection::open(&path).unwrap();
    db.query_row("SELECT count(*) FROM video", [], |r| r.get::<_, i64>(0)).unwrap();
    let cold_open = t.elapsed();

    // Page queries: newest PAGE items strictly before a moving cursor.
    let mut page_times = Vec::with_capacity(QUERIES);
    let mut cursor = i64::MAX;
    let mut checksum = 0u64;
    for _ in 0..QUERIES {
        let t = Instant::now();
        let mut st = db
            .prepare_cached("SELECT id, author, create_time_ms FROM video WHERE create_time_ms < ?1 ORDER BY create_time_ms DESC LIMIT ?2")
            .unwrap();
        let rows: Vec<(String, String, i64)> = st
            .query_map(params![cursor, PAGE as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        page_times.push(t.elapsed());
        checksum += rows.len() as u64 + rows.iter().map(|r| r.0.len() as u64).sum::<u64>();
        if let Some(last) = rows.last() {
            cursor = last.2;
        }
    }

    // Per-author feed (a profile tab).
    let mut author_times = Vec::with_capacity(QUERIES);
    for q in 0..QUERIES {
        let author = format!("author_{:04}", q * 7 % 5_000);
        let t = Instant::now();
        let mut st = db
            .prepare_cached("SELECT id FROM video WHERE author = ?1 ORDER BY create_time_ms DESC LIMIT ?2")
            .unwrap();
        let n = st.query_map(params![author, PAGE as i64], |r| r.get::<_, String>(0)).unwrap().count();
        checksum += n as u64;
        author_times.push(t.elapsed());
    }
    std::hint::black_box(checksum);

    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    drop(db);
    let _ = std::fs::remove_file(dir.join("feed.db-wal"));
    let _ = std::fs::remove_file(dir.join("feed.db-shm"));

    (path.display().to_string(), size, write, cold_open, median(page_times.clone()), p99(page_times), median(author_times))
}

// ------------------------------------------------------------------------- JSON

fn json_bench(dir: &std::path::Path, recs: &[Rec]) -> (String, u64, Duration, Duration, Duration, Duration, Duration) {
    let path = dir.join("feed.json");
    let _ = std::fs::remove_file(&path);

    let t = Instant::now();
    let bytes = serde_json::to_vec(recs).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let write = t.elapsed();

    // Cold load: read + parse the whole document, then answer the first page.
    let t = Instant::now();
    let loaded: Vec<Rec> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut sorted: Vec<&Rec> = loaded.iter().collect();
    sorted.sort_by(|a, b| b.create_time_ms.cmp(&a.create_time_ms));
    let first_page: Vec<&&Rec> = sorted.iter().take(PAGE).collect();
    assert_eq!(first_page.len(), PAGE);
    let cold_load = t.elapsed();

    // Page queries over the in-memory sorted vector (binary search by cursor).
    let mut page_times = Vec::with_capacity(QUERIES);
    let mut cursor = i64::MAX;
    let mut checksum = 0u64;
    for _ in 0..QUERIES {
        let t = Instant::now();
        let at = sorted.partition_point(|r| r.create_time_ms >= cursor);
        let page = &sorted[at..(at + PAGE).min(sorted.len())];
        page_times.push(t.elapsed());
        checksum += page.iter().map(|r| r.id.len() as u64).sum::<u64>();
        if let Some(last) = page.last() {
            cursor = last.create_time_ms;
        }
    }

    // Per-author feed: linear scan without an index (the honest JSON baseline).
    let mut author_times = Vec::with_capacity(QUERIES);
    for q in 0..QUERIES {
        let author = format!("author_{:04}", q * 7 % 5_000);
        let t = Instant::now();
        let n = sorted.iter().filter(|r| r.author == author).take(PAGE).count();
        author_times.push(t.elapsed());
        checksum += n as u64;
    }
    std::hint::black_box(checksum);

    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as u64;
    let jp99 = p99(page_times.clone());
    (path.display().to_string(), size, write, cold_load, median(page_times), jp99, median(author_times))
}

fn main() {
    println!("P02 — feed cache: SQLite (WAL) vs JSON document (research prototype)");
    println!("records: {N}, page size: {PAGE}, queries per op: {QUERIES}\n");

    let recs: Vec<Rec> = (0..N).map(record).collect();
    let dir = std::env::temp_dir().join("tiktokrs-p02");
    std::fs::create_dir_all(&dir).unwrap();

    let (sp, ssize, swrite, scold, spage, sp99, sauthor) = sqlite_bench(&dir, &recs);
    let (jp, jsize, jwrite, jcold, jpage, jp99, jauthor) = json_bench(&dir, &recs);

    println!("{:<26} {:>14} {:>14}", "", "SQLite", "JSON");
    println!("{:<26} {:>14} {:>14}", "store", sp.rsplit('\\').next().unwrap(), jp.rsplit('\\').next().unwrap());
    println!("{:<26} {:>14.2} {:>14.2}", "size (MiB)", ssize as f64 / 1048576.0, jsize as f64 / 1048576.0);
    println!("{:<26} {:>14?} {:>14?}", "bulk write", swrite, jwrite);
    println!("{:<26} {:>14?} {:>14?}", "cold start -> first page", scold, jcold);
    println!("{:<26} {:>14?} {:>14?}", "page query (median)", spage, jpage);
    println!("{:<26} {:>14?} {:>14?}", "page query (p99)", sp99, jp99);
    println!("{:<26} {:>14?} {:>14?}", "author query (median)", sauthor, jauthor);

    println!("\nNote: the JSON page query is a binary search over an in-memory");
    println!("vector, i.e. the best case for JSON (everything already loaded, and");
    println!("only because cold start paid the full parse). Its author query is a");
    println!("linear scan, which is what a real implementation would pay per tap.");

    let _ = std::fs::remove_dir_all(&dir);
}

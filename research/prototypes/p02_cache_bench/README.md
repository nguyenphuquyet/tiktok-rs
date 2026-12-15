# p02 — Feed cache: SQLite (WAL) vs a JSON document

**Classification:** research prototype, local I/O only, synthetic data.
**Measured:** 2026-12-14. **Verdict:** the ytm-rs "files only" model does not survive a video
feed; SQLite earns its place, but only for indexed queries — cold start is not the reason.

## Objective

ytm-rs persists everything as files (`app.ron` config, JSON response fragments, image folders)
and contains no SQLite at all. A TikTok-style client must keep several tens of thousands of
video records so that scrolling back, resuming, and offline browsing do not re-fetch. The
question is whether a document store is adequate at that scale, or whether a real index is
required.

## Implementation

`50,000` synthetic records shaped like a Display API *Video Object* plus the fields a feed
needs: 19-digit `id` kept as **text** (it exceeds 2^53 and would lose precision as a JSON
number), author, ~140–200 char description, `create_time_ms`, duration, a ~300-byte signed CDN
URL, four counters, `is_ad`, and the server cursor.

Two stores, same three operations:

* **SQLite** (`rusqlite`, bundled): `journal_mode=WAL`, `synchronous=NORMAL`, two indexes
  (`create_time_ms DESC`, `(author, create_time_ms DESC)`), one transaction for the bulk insert,
  then `wal_checkpoint(TRUNCATE)`. Page queries use `prepare_cached` and a strict `<` cursor.
* **JSON** (`serde_json`): one `to_vec` + `write`, then a full read + parse on "cold start",
  one sort by `create_time_ms DESC`, and queries over the in-memory `Vec<&Rec>` — i.e. **the
  best possible case for JSON**, because the cold start already paid the parse.

`200` page queries and `200` per-author queries per store; medians and p99 of per-query time.
A checksum over every result is fed to `std::hint::black_box` so LLVM cannot delete the query
loops (an earlier run reported a 0 ns author query for exactly that reason).

## Test procedure

```
cargo build --release
.\target\release\p02_cache_bench.exe
```

Writes `feed.db` / `feed.json` under `%TEMP%\tiktokrs-p02` and deletes the directory afterwards.

## Measured results

```
records: 50000, page size: 20, queries per op: 200

                                   SQLite           JSON
store                             feed.db      feed.json
size (MiB)                          32.21          34.01
bulk write                     1.8118614s     189.1352ms
cold start -> first page         6.6667ms     168.1631ms
page query (median)                89.6µs          100ns
page query (p99)                  303.9µs          400ns
author query (median)              96.8µs        691.1µs
```

An earlier run (same binary logic, before the anti-elision checksum) showed cold start
`6.59 ms` vs `106.39 ms`; the JSON number moves with page-cache warmth, the SQLite number
barely does.

## Reading the numbers

* **Cold start**: SQLite wins by ~25× because `SELECT ... LIMIT 20` touches one index page
  and 20 rows; JSON must read and parse 34 MiB. This is the number that decides
  time-to-first-paint for a cold app launch.
* **Page query**: JSON looks 900× faster only because it is a binary search over a vector that
  is already fully resident *and* because the cold start was paid up front. Comparing
  `6.67 ms + 89.6 µs` against `168 ms + 0.1 µs` is the honest comparison, and SQLite still wins
  by an order of magnitude for the first page.
* **Author query**: this is the tap-a-profile case. JSON's linear scan costs `691 µs` per tap
  and grows with the store; SQLite's index makes it `96.8 µs` and flat. This is the operation
  JSON cannot fix without building an index — at which point it is a database.
* **Bulk write**: JSON is 9.6× faster to *write* (one buffer, one file). Writing 50k records
  happens once per sync, so this does not outweigh the read-side losses.
* **Size**: SQLite's B-tree + two indexes is slightly *smaller* than the JSON text here because
  JSON repeats field names 50,000 times.

## Limitations

* Synthetic records; a real feed has far more skew (a few prolific authors, many one-video
  authors) and real descriptions.
* Single writer, no concurrent readers. A production client will read on the UI thread and
  write on the network task; WAL is designed for that but was not measured under contention.
* No FTS, no blob/thumbnail storage, no migrations. Thumbnails on disk were not measured.
* Numbers are for a warm page cache on a machine with 4 logical cores; they are not a
  cross-platform claim. `rusqlite` bundles SQLite, so the library is identical, but the OS
  page cache is not.

## Conclusions

1. Keep SQLite for **indexed, mutable, paginated** data: video records, cursors, author feeds,
   and later watch history / position. ADR-0006 adopts it.
2. Keep files for **small, whole-document** state (settings, window geometry, session blobs) —
   the ytm-rs pattern is right there, and a database would be overkill.
3. Store TikTok ids as `TEXT`. This is not a micro-optimisation: JSON numbers lose the low
   digits above 2^53, and a wrong id is an unrecoverable cache.
4. Do not model a feed as a JSON array that is rewritten on every page. The write path is
   cheap, the read path is not, and the failure mode (full reparse on launch) is exactly the
   one users notice.

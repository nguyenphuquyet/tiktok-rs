# ADR-0006 — Database

**Status:** Accepted
**Date:** 2026-12-14
**Related:** `TIKTOK_DATA_MODELS.md` §3, `prototypes/p02_cache_bench`, `SECURITY_REVIEW.md` S7/S11,
`TECHNOLOGY_SELECTION.md` §7

---

## Context

The app stores a small, relational, single-user dataset:

* accounts (one or more `open_id`s) and their granted scopes;
* the authorizing user's public videos — 20 per page, potentially thousands over time;
* per-endpoint cursors (`cursor` in **milliseconds**, `has_more`);
* resume positions per video;
* asset metadata for cached covers/avatars (bytes live on disk).

It also needs settings, window state, and session blobs. Those are documents, not relations.

The constraints: embeddings in a desktop binary (no system service), a single process with
concurrent UI/network threads, crash safety, and a hard requirement that **no token is ever stored
in the database**.

p02 benchmarked the two obvious options at 50,000 records on the research host: SQLite versus a
single JSON file. The result was decisive:

| Operation | SQLite (WAL) | JSON file |
|---|---|---|
| File size | 32.21 MiB | 34.01 MiB |
| Bulk insert | 189 ms | 1.81 s |
| Cold open + first query | 6.67 ms | 168 ms |
| Page query median / p99 | 89.6 µs / 303.9 µs | 100 ns / 400 ns (in-memory scan) |
| Per-author query median | 96.8 µs | 691.1 µs |

The JSON "win" on page queries is an artefact of keeping the whole file in memory; it loses on
durability, cold start, and every write. p02 also found a real bug class: a `p99` computed on an
empty vector underflowed, and an author query was elided by LLVM — both fixed before the numbers
above were taken.

## Decision

**SQLite via `rusqlite` with the `bundled` feature. One writer task, a small read pool, WAL,
`user_version` migrations.**

Specifics:

1. **`bundled`** compiles SQLite into the binary. No system dependency, identical version on every
   platform, no "works on my machine" driver differences.
2. **WAL** (`journal_mode=WAL`) so readers do not block the writer; `synchronous=NORMAL` because
   p02 shows the workload is dominated by reads and the durability requirement is "lose at most the
   last page on power loss", not "never lose a byte".
3. **One writer.** All writes go through a single `store` task over a bounded channel. SQLite
   permits one writer at a time anyway; serialising in-process avoids `SQLITE_BUSY` retry churn and
   makes transaction boundaries obvious.
4. **Read pool** of 2–4 connections (`r2d2_sqlite` optional). Read-only queries may run
   concurrently with the writer under WAL.
5. **`id TEXT PRIMARY KEY`.** Video ids are 19 digits and exceed `2^53`; storing them as `INTEGER`
   silently corrupts the low digits. This is the single most important schema decision
   (`TIKTOK_DATA_MODELS.md` §1.3).
6. **Time as integers.** `create_time` in **seconds**, `cursor` in **milliseconds**, stored as
   `INTEGER` and wrapped in `UnixSeconds`/`UnixMillis` at the Rust boundary. No formatted strings,
   no SQLite date functions.
7. **Migrations** are numbered SQL files applied in one transaction, tracked by `PRAGMA
   user_version`. No ORM, no auto-diffing. A failed migration rolls back and the app refuses to
   start rather than running on a half-migrated schema.
8. **Documents stay as files** — settings, window geometry, and any session blob. They are not
   relational, are written rarely, and benefit from atomic replace. See `ADR-0007`.

**Rejected:**

* **`sqlx`** — async ergonomics do not pay for a build-time database requirement and a heavier
  dependency tree in a desktop binary.
* **`sled` / `redb`** — no SQL, no ad-hoc inspection with standard tools, less operational
  maturity for a schema this relational.
* **JSON files** — p02; and a single file has no transaction boundary for a page of 20 videos.
* **An embedded server (Postgres/DuckDB)** — absurd for a single-user client.

## Consequences

**Positive**

* Cold start is ~7 ms for 50k records, so the app can render a cached page before the network
  answers (the startup sequence in `PROPOSED_ARCHITECTURE.md` §5 relies on this).
* A page upsert is one transaction: the UI never sees half a page.
* The file is inspectable with any SQLite tool, which makes support and testing practical.
* `bundled` removes an entire class of packaging failures.

**Negative / risks**

* **`rusqlite` is synchronous.** It must run on `spawn_blocking`/the writer task, never on an async
  worker. A blocking call on a tokio worker is a latency bug.
* **`bundled` increases build time** (C compilation) and needs a C toolchain in CI. Acceptable.
* **WAL leaves `-wal`/`-shm` files**; backup/export must checkpoint or copy all three.
* **No encryption at rest.** SQLite SEE is not free; application-level encryption needs a key the
  app must also hold. Policy: the database is protected by OS file permissions, and this is stated
  to the user rather than pretended (`SECURITY_REVIEW.md` S15).
* **Schema drift** is a real risk as TikTok adds fields (`is_aigc` appeared in 2026). Migrations
  must be additive and defaults must exist for every new column.

## Invariants

1. **No token, secret, or `Authorization` value is ever written to SQLite.** Tokens live in the OS
   keyring (`ADR-0004`, `INTERFACE_CONTRACTS.md` §2.1).
2. **`upsert_batch` is a single transaction.** A page is all-or-nothing.
3. **`INSERT … ON CONFLICT(id) DO UPDATE`** for videos, so a cover refresh updates rather than
   duplicates.
4. **Paging is stable**: `ORDER BY create_time DESC, id DESC`, so two videos sharing a timestamp do
   not swap between pages.
5. **Foreign keys are ON**, with `ON DELETE CASCADE` from `account` to `video` to `playback`/`asset`.
6. **Every migration is transactional** and idempotent under `user_version`.
7. **A corrupt database is renamed, not silently deleted**: `app.db` → `app.db.corrupt-<ts>`, a new
   database is created, and the user is told what happened.
8. **The writer task owns the connection.** No other task holds a write handle.
9. **No business logic in SQL.** "Which page to fetch next" is decided in `app`; the store only
   reads and writes rows.

## Schema ownership

The canonical schema is `TIKTOK_DATA_MODELS.md` §3 (`account`, `video`, `cursor`, `playback`,
`asset`). Changes to it require a migration file and an update to that document in the same change.
The `asset` table's `url_hash` currently keys on the signed URL; the intended refinement is to key
on the CDN object path so a re-signed URL hits the same cached cover (`TIKTOK_DATA_MODELS.md` §3,
note).

## Evidence

* `[F]` p02 measurements, 2026-12-14, 50,000 synthetic records, 4 logical cores, bundled SQLite.
* `[F]` Video ids are 19 digits; JSON number parsing loses precision above `2^53`
  (`tiktok-api-v2-video-object`, 2026-11-26).
* `[F]` `create_time` seconds vs `cursor` milliseconds — same page and `/tiktok-api-v2-video-list`.
* `[F]` `cover_image_url` TTL 6 h; re-resolve via `/v2/video/query/`.
* `[A]` (M) `synchronous=NORMAL` is an acceptable durability trade for a cache-like dataset.
* `[A]` (H) A single writer is sufficient: the app's write rate is bounded by 600 requests/min and
  20 videos per request.

## Revisit triggers

* Measured write contention on the single writer (unlikely at this scale) → shard by endpoint or
  move asset metadata out.
* A requirement for encrypted local storage → evaluate SQLCipher/SEE or application-level
  encryption with an OS-held key.
* A search feature (only possible if TikTok ever exposes one) → FTS5 table and a migration.
* Multi-window or multi-process → SQLite still works, but the single-writer assumption must become
  a cross-process lock.

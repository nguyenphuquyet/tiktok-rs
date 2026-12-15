# Proposed Architecture (V1 — superseded)

> **V2 notice.** This document assumed the official Developer API was the data plane and therefore
> described a creator-companion product. It is retained as history and is **superseded by
> `RUST_CLIENT_ARCHITECTURE.md`** (V2, 2026-12-14). The V2 evidence is in `README.md`; the
> falsification record is in `PREVIOUS_RESEARCH_CRITIQUE.md`.

**Status:** proposal for human approval. No production code exists. This describes the shape the
implementation should take **if** the scope in `FINAL_RESEARCH_REPORT.md` §2–§3 is approved.

---

## 1. Design principles

1. **The unavailable is a type, not a `todo!()`.** `PlaybackSource::Unavailable` and
   `Source::OwnProfile` exist so that unsupported features cannot be reached by accident.
2. **One direction of dependency.** `app → ui → core → api/media/store → platform`. Nothing
   points back.
3. **The UI thread never blocks.** No `await`, no I/O, no locks held across a frame.
4. **Secrets have one owner.** Only `auth` touches tokens; everything else sees `Account`.
5. **Policy is data.** Transfer policy, cache TTLs, and rate limits are values, not constants
   buried in call sites.
6. **Every boundary is a trait.** `ContentSource`, `MediaEngine`, `TokenStore`, `Platform` can be
   faked in tests without a network, a GPU, or a keyring.

---

## 2. Workspace layout

```
tiktok-rs/                        (workspace root, virtual manifest)
├── Cargo.toml                    [workspace] members + workspace.dependencies
├── rust-toolchain.toml
├── deny.toml                     licence allow-list (LGPL build, Slint tier)
├── crates/
│   ├── tiktok-rs/               binary: wiring, CLI, single-instance, updater
│   ├── app/                     application services: sessions, feed orchestration, commands
│   ├── ui/                      Slint UI + view models; no I/O
│   ├── core/                    domain types, traits, errors, events (no deps on api/store)
│   ├── api/                     official API client: auth, user, video, oembed, rate limiting
│   ├── media/                   libmpv wrapper, render thread, frame ring, transfer policy
│   ├── store/                   SQLite repositories, migrations, asset cache
│   ├── platform/                OS integration: opener, keyring, power, single-instance, paths
│   └── telemetry/               tracing setup, redaction, local metrics ring buffer
├── migrations/                  numbered .sql
├── third_party/                 libmpv build manifest + licences
└── tests/                       cross-crate integration tests (live-api gated)
```

**Why a workspace and not one crate** (`ADR-0008`): ytm-rs is a single crate with ~50 modules and
compensates with three vendored forks (`YTM_RS_ARCHITECTURE_AUDIT.md` §1). A workspace makes the
dependency direction *enforced by the compiler*: `core` cannot accidentally depend on `api`, and
`ui` cannot open a socket. It also lets `media` isolate `unsafe` FFI and lets CI test `api` without
linking libmpv.

**Why not more crates:** one crate per *layer*, not per type. Nine crates is already at the edge of
what a small team can maintain.

---

## 3. Layer responsibilities

### `core` — domain, no I/O

```rust
pub struct Video { /* TIKTOK_DATA_MODELS §1.3 */ }
pub enum PlaybackSource { Unavailable { .. }, LocalFile { .. }, Manifest { .. }, Embed { .. } }
pub struct Account { open_id, display_name, scopes, /* no tokens */ }

pub trait ContentSource: Send + Sync {
    async fn own_profile(&self) -> Result<User, ApiError>;
    async fn list_own_videos(&self, cursor: Option<UnixMillis>, max: u8) -> Result<VideoPage, ApiError>;
    async fn query_videos(&self, ids: &[VideoId]) -> Result<Vec<Video>, ApiError>;
    async fn resolve_link(&self, url: &Url) -> Result<LinkPreview, ApiError>;
}

pub trait MediaEngine: Send {
    fn load(&mut self, source: PlaybackSource) -> Result<(), MediaError>;
    fn play(&mut self); fn pause(&mut self); fn seek(&mut self, to: Duration);
    fn set_volume(&mut self, v: f32);
    fn state(&self) -> PlaybackState;
}
```

`core` knows nothing about HTTP, SQLite, or mpv. That is what makes the capability matrix
testable: a `FakeContentSource` that returns `Err(ApiError::Unsupported)` proves the UI degrades.

### `api` — the only crate that knows TikTok

* `auth/` — PKCE (hex!), loopback listener, token broker client, refresh single-flight.
* `client/` — `reqwest::Client`, base URLs, bearer injection, envelope parsing, `log_id` capture.
* `limits/` — token bucket per endpoint (600/min), `Retry-After`, backoff with jitter.
* `models/` — wire types (serde), converted into `core` types at the boundary.

`api` must not depend on `store` or `ui`. It returns domain errors, not HTTP errors.

### `media` — the only crate with `unsafe`

* `engine/mpv.rs` — context creation, property/command bridge, event pump.
* `render.rs` — render thread, `mpv_render_context`, triple ring, D3D11/GL target.
* `transfer.rs` — the p04 policy: sequential-first, adaptive ranges, buffer targets.
* `spike/` (temporary) — the validation harness for `ADR-0005`.

`media` exposes `MediaEngine` and `FrameSink`. It never parses JSON and never touches the DB.

### `store` — SQLite + assets

* repositories (`videos`, `accounts`, `cursors`, `playback`, `assets`), one transaction per
  command, migrations at startup.
* asset cache: content-addressed files + `asset` table + LRU eviction with a byte budget.
* no business logic: "what to fetch" lives in `app`.

### `app` — orchestration

* `Session` (signed in / out), `FeedService` (paging, dedupe, cover refresh), `PlayerService`
  (owns `MediaEngine`, applies the transfer policy), `CommandBus` (UI → app).
* This is where ytm-rs's 116-variant enum is replaced: one typed channel per service, each with a
  small command enum and an event stream (`INTERFACE_CONTRACTS.md`).

### `ui` — Slint + view models

* Declarative `.slint` files; Rust view models expose properties and callbacks.
* The video surface is a Slint item backed by our texture; no `WebView`, no `<video>`.
* No `reqwest`, no `rusqlite`, no `mpv` in this crate's dependency graph — enforced in CI by a
  `cargo tree` assertion.

### `platform` — OS edges

* open URL in system browser, keyring access, keep-awake, single-instance lock, app-data paths,
  DPI/theme queries, "reveal in folder".
* No vendored forks: if a platform behaviour is wrong, wrap it here (`ADR-0009`).

---

## 4. Runtime topology

```
┌─────────────────────── UI thread (winit event loop) ───────────────────────┐
│ Slint render + input; view models; texture upload of the newest frame      │
└───────────────▲───────────────────────────────────┬────────────────────────┘
                │ FrameReady(generation)             │ Command (typed)
                │ Event (typed)                      ▼
┌───────────────┴────────────────────────────────────────────────────────────┐
│ app: tokio multi-thread runtime                                             │
│  SessionService · FeedService · PlayerService · RefreshScheduler            │
│  bounded channels (capacity ~64) · cancellation tokens · no blocking calls  │
└───────┬─────────────────┬──────────────────┬───────────────────────────────┘
        │                 │                  │
   ┌────▼────┐      ┌─────▼─────┐      ┌─────▼──────┐
   │ api     │      │ store     │      │ media      │
   │ reqwest │      │ rusqlite  │      │ mpv core   │
   │ (async) │      │ (spawn_   │      │ (own OS    │
   │         │      │  blocking)│      │  thread)   │
   └─────────┘      └───────────┘      └─────┬──────┘
                                             │ render thread (dedicated)
                                       ┌─────▼──────┐
                                       │ mpv_render │
                                       │ triple ring│
                                       └────────────┘
```

**Threads, counted `[A]` (M):**

| Thread | Count | Owns |
|---|---|---|
| UI / event loop | 1 | Slint, presentation |
| tokio workers | N = cores (capped 8) | all async I/O |
| blocking pool | ≤ 4 | SQLite writes, file I/O |
| mpv core | 1+ (mpv internal) | demux/decode |
| mpv render | 1 | the only legal `mpv_render_*` caller |
| audio | mpv internal | AO |

**Rule `[F]`:** the render thread never calls non-render libmpv APIs and never waits on the core;
the event pump in `api`/`app` forwards state changes. This is exactly the contract in
`render.h` and the reason `ADVANCED_CONTROL` is opt-in.

---

## 5. Startup sequence

```
1. parse CLI (--login is NOT a thing here; auth is OAuth in the browser)
2. single-instance lock; if another instance, forward argv and exit
3. load config (file) + window state
4. open keyring; load Account if present (no network)
5. open SQLite; run migrations (transactional)
6. construct reqwest client, token bucket, api client
7. spawn app runtime; start SessionService (validate token in background)
8. build UI; show cached feed immediately (no spinner on a warm start)
9. if token < 5 min: refresh in background, surface a non-blocking banner on failure
10. mpv: lazy — create the core only when the first playable source exists
```

Step 10 matters: there is no point starting an engine that has nothing to play
(`PlaybackSource::Unavailable` is the default state).

---

## 6. Data flow: paging the user's own videos

```
UI "load more" ──► FeedService::next_page
                      │ read cursor from store (open_id, 'video.list')
                      ├─ if online: api.list_own_videos(cursor, 20)
                      │     ├─ 200 ok  → upsert videos (id TEXT), save cursor(ms), emit PageLoaded
                      │     ├─ 429     → schedule retry, emit RateLimited(retry_at)
                      │     ├─ 401     → RefreshScheduler.force() once, then retry once
                      │     └─ 403/scope → emit ScopeMissing(scope), disable the tab
                      └─ if offline: store.page(open_id, cursor) → emit PageLoaded(from_cache)
```

**Invariants:**

* The cursor stored is the one the server returned, in **milliseconds**, never derived from
  `create_time` (seconds).
* Upsert is `INSERT ... ON CONFLICT(id) DO UPDATE`, so a cover refresh does not duplicate rows.
* `has_more = false` is stored; a subsequent "load more" must not re-request.
* A cache page and a network page are the same type; the UI cannot tell (except for a "cached"
  chip), so offline mode is not a separate screen.

---

## 7. Error model

```rust
pub enum AppError {
    Auth(AuthError),        // NotSignedIn, RefreshFailed, ScopeMissing
    Api(ApiError),          // RateLimited{retry_at}, Unsupported, Network, Malformed
    Media(MediaError),      // NoSource, DecodeFailed, DeviceLost
    Store(StoreError),      // Io, Migration, Corrupt
    Policy(PolicyError),    // UnsupportedSurface  <- the capability matrix as an error
}
```

`PolicyError::UnsupportedSurface` is raised when code asks for a surface the product does not
support (a feed, another user's videos). It is a **programming error**, asserted in debug builds,
and a clean "not available" in release. This is how the research finding is enforced rather than
documented.

---

## 8. Feature flags and build profiles

| Feature | Default | Purpose |
|---|---|---|
| `dev-tokens` | off | manual token paste for API testing (`AUTHENTICATION_ARCHITECTURE.md` §5) |
| `live-api` | off | integration tests that hit the real API with a token from env |
| `mpv-system` | off | link the system libmpv instead of the bundled build |
| `telemetry-local` | on | local metrics ring buffer; never network |

Build profiles: `dev` (debug + `dev-tokens`), `release` (LTO thin, no dev features), `dist`
(stripped, signed, bundled libmpv).

---

## 9. What this architecture deliberately does not contain

* No web engine, no `<video>`, no iframe host. Playback is native or absent.
* No request signing, no browser impersonation, no UA spoofing.
* No feed/search/comment services, because no supported API exists for them.
* No plugin system, no scripting, no `yt-dlp`-style external fallback.
* No vendored forks of UI crates.

Each omission maps to a row in `API_CAPABILITY_MATRIX.md` and a clause in
`LEGAL_AND_COMPLIANCE.md`. That is the point: the architecture is the capability matrix made
structural.

---

## 10. Migration path if TikTok grants more access

If TikTok later offers a native playback or feed programme, the change is additive:

1. Add a `ContentSource` implementation for the new endpoints (`api`).
2. Add a `PlaybackSource::Manifest`/`Stream` producer (`app`).
3. `media` already accepts manifests and local files; no engine change.
4. `PolicyError::UnsupportedSurface` is removed for that surface.
5. No UI rewrite, because the UI consumes domain types, not endpoints.

That is the test of whether this architecture is right: new *capability* should be an
implementation, not a redesign.

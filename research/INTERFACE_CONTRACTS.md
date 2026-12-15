# Interface Contracts

> **V1 — retained as input.** The V2 interfaces are in `RUST_CLIENT_ARCHITECTURE.md` §4 and §9.
> One V1 contract is deliberately absent from V2: there is **no signing trait** of any kind
> (`ADR-0011`).
>
> **V2.1 addition (2026-12-14):** §2.4–§2.8 define the opt-in session-handoff contracts
> (`LoginSurface`, `SessionStore`, `CookiePolicy`, `SessionProbe`, `AccountRegistry`). They are
> gated by `ADR-0015`/`ADR-0016` and are absent from the default build. There is still no signing
> contract.

**Status:** proposal. These are the seams between crates. Each contract states its purpose, the
exact signatures, the invariants a caller may rely on, and how it is faked in tests.

Conventions:

* `async fn` in traits requires either `async-trait` or Rust ≥ 1.75 native AFIT; for object
  safety (`dyn`) the proposal uses `#[async_trait]` on the two traits that need it
  (`ContentSource`, `TokenStore`). Everything on the render path is **synchronous** by design.
* All ids are `VideoId(String)` / `OpenId(String)` newtypes, never bare `String`.
* Times are `UnixSeconds` / `UnixMillis` newtypes (`TECHNOLOGY_SELECTION.md` §6).
* Errors are domain enums; no `Box<dyn Error>` crosses a crate boundary.

---

## 1. `ContentSource` — the supported API surface, and only that

```rust
#[async_trait]
pub trait ContentSource: Send + Sync {
    /// The authorizing user's profile.
    async fn own_profile(&self) -> Result<User, ContentError>;

    /// The authorizing user's public videos, newest first.
    /// `cursor` is the opaque value from the previous page (UTC ms), or None for the first page.
    /// `max` is clamped to 1..=20.
    async fn list_own_videos(
        &self,
        cursor: Option<UnixMillis>,
        max: u8,
    ) -> Result<VideoPage, ContentError>;

    /// Re-resolve metadata for known ids (used when a cover expires).
    async fn query_videos(&self, ids: &[VideoId]) -> Result<Vec<Video>, ContentError>;

    /// Metadata for a pasted share link. Returns a preview, never a media URL.
    async fn resolve_link(&self, url: &Url) -> Result<LinkPreview, ContentError>;
}
```

**Invariants**

1. `list_own_videos` never returns another user's videos. It is not a parameter, so it cannot be
   asked for (`API_CAPABILITY_MATRIX.md` 2.4).
2. `VideoPage.cursor` is exactly what the server returned, in milliseconds, and is `None` when
   `has_more == false`.
3. `query_videos` accepts at most 20 ids; more is `ContentError::InvalidArgument` (the docs do
   not state a limit, so the client imposes the list endpoint's).
4. No method returns a playable URL. `Video` has no such field by construction
   (`TIKTOK_DATA_MODELS.md` §1.3).
5. `resolve_link` must not follow a redirect into the web app's private API; it uses oEmbed
   only.

**Errors** — `ContentError`: `NotSignedIn`, `ScopeMissing { scope }`, `RateLimited { retry_at }`,
`Network { retryable }`, `Malformed { log_id }`, `Unsupported` (a surface that has no API),
`InvalidArgument`.

**Test double** — `FakeContentSource` with a scripted queue of pages and errors. Every UI state
(empty, rate-limited, scope-missing, offline) is reachable without a network.

---

## 2. Auth

### 2.1 `TokenStore` — the only place secrets live

```rust
#[async_trait]
pub trait TokenStore: Send + Sync {
    async fn load(&self, open_id: &OpenId) -> Result<Option<TokenSet>, StoreError>;
    /// Replaces the whole set. There is no partial update: rotation is atomic.
    async fn store(&self, open_id: &OpenId, tokens: &TokenSet) -> Result<(), StoreError>;
    async fn remove(&self, open_id: &OpenId) -> Result<(), StoreError>;
}
```

**Invariants**

1. `store` is replace-only. A partial update could persist a new access token with an old
   refresh token, which the server has already invalidated (`AUTHENTICATION_ARCHITECTURE.md` §6).
2. `load` returns `None`, not an error, when the account is absent.
3. `TokenSet` implements `Debug` as `TokenSet { access: <redacted>, refresh: <redacted>, .. }`
   and is never `Display`ed.
4. The production implementation is keyring-backed; the test implementation is an in-memory map.

### 2.2 `TokenBroker` — the only component that knows `client_secret`

```rust
#[async_trait]
pub trait TokenBroker: Send + Sync {
    async fn exchange(&self, code: &str, verifier: &str, redirect_uri: &Url)
        -> Result<TokenSet, AuthError>;
    async fn refresh(&self, refresh_token: &SecretString) -> Result<TokenSet, AuthError>;
    async fn revoke(&self, token: &SecretString) -> Result<(), AuthError>;
}
```

**Invariants**

1. `exchange` is called at most once per `code`.
2. `refresh` is called by `SessionService` under a single-flight mutex; concurrent callers get the
   same future (`AUTHENTICATION_ARCHITECTURE.md` §6.3).
3. The broker never returns a `TokenSet` with `access_expires_at` in the past without
   `AuthError::ClockSkew`.
4. A `DevBroker` implementation (feature `dev-tokens`) accepts pasted tokens and makes no network
   call; it is the only implementation allowed to read a token from stdin.

### 2.3 `AuthFlow` — loopback + PKCE, UI-independent

```rust
pub struct AuthRequest { pub url: Url, pub state: String, pub verifier: SecretString }

pub trait AuthFlow {
    /// Binds 127.0.0.1:0, returns the URL to open and a future for the callback.
    fn begin(&self, scopes: &[Scope]) -> Result<(AuthRequest, CallbackFuture), AuthError>;
}
```

**Invariants** (all measured or exercised by p01): bind loopback only; static path; random
`state` compared before `code`; single-use listener; `error` is a normal outcome; read until end
of headers; treat `ConnectionReset` as EOF; 120 s timeout.

### 2.4 `LoginSurface` — the only thing that can produce a live session

```rust
pub struct LoginRequest {
    pub account: AccountId,          // reserved by the parent before spawn
    pub profile_dir: PathBuf,        // under app-data/profiles/<uuid>, user-only
    pub session_only: bool,          // never persisted; pipe handoff
    pub policy: u16,                 // CookiePolicy version
}

pub enum LoginOutcome {
    Captured { account: AccountId, cookies: usize },
    Cancelled,
    TimedOut,
    ChallengeUnresolved,
    Failed(AuthError),
}

pub trait LoginSurface: Send + Sync {
    async fn run(&self, req: LoginRequest) -> LoginOutcome;
}
```

**Invariants**

1. The surface renders **only** TikTok's own page. There is no `url` field on `LoginRequest` and
   no code path that supplies one; the entry URL is a compiled-in constant in `auth-webview`.
2. It never receives, stores, or returns a credential value. The outcome carries counts and
   classes only.
3. On `Captured`, the snapshot already exists in the store (keyring-direct) or in the parent's
   memory (`session_only`). The surface never returns cookie values through its return type.
4. `Failed` carries an `AuthError` variant; no page text, cookie name+value, or URL with query
   strings may be constructed by the implementation.
5. Exactly one login runs at a time; the second `run` call waits on the registry, it does not spawn.
6. The profile directory is gone when `run` returns, on every path.
7. The fake implementation used by `auth` tests returns each `LoginOutcome` in turn and never
   touches a filesystem or a keyring.

### 2.5 `SessionStore` — sealed snapshot persistence

```rust
#[async_trait]
pub trait SessionStore: Send + Sync {
    async fn load(&self, id: AccountId) -> Result<Option<SessionSnapshot>, StoreError>;
    /// Replace-only and atomic. Commits by writing the `meta` entry last.
    async fn store(&self, snap: &SessionSnapshot) -> Result<(), StoreError>;
    /// Idempotent; removes visibility (`meta`) first, then chunks.
    async fn delete(&self, id: AccountId) -> Result<(), StoreError>;
    /// Deletes chunks not referenced by any `meta`; returns the count removed.
    async fn sweep(&self) -> Result<u32, StoreError>;
}
```

**Invariants**

1. `load` validates schema, policy version, account binding, sha256, and every cookie's domain/
   expiry/allow-list membership. Any failure is `Err(StoreError::Corrupt)`, never a partial jar.
2. `store` never merges: there is no `update_cookie`. A partial update could persist a session
   the server already rotated.
3. The account id is bound into the committed blob; swapping A's bytes into B's key fails `load`.
4. `load` returns `None` (not an error) when the account is absent.
5. `delete` makes the session invisible before any cleanup work, so a crash cannot resurrect it.
6. No implementation writes a file. A keyring-unavailable backend returns
   `StoreError::KeyringUnavailable`; there is no `FileSessionStore` in the crate graph.
7. `store` rejects a snapshot > 16 KiB as `TooLarge` rather than chunking without bound.

### 2.6 `CookiePolicy` — pure, versioned, testable

```rust
pub enum Verdict { Allow, Defer, Deny(DenyReason) }

pub trait CookiePolicy: Send + Sync {
    fn permits(&self, raw: &RawCookie) -> Verdict;
    fn version(&self) -> u16;
}
```

**Invariants**

1. Pure with respect to network, clock (except an injected `now` for expiry), and filesystem.
2. Deny is checked **before** allow: a name on both lists is denied, and the test asserts it.
3. Every name in the attestation deny-list (`msToken`, `_abck`, `bm_sz`, `bm_sv`, `ak_bmsc`,
   `s_v_web_id`, `sdkid`, plus classifier-derived patterns) returns `Deny`.
4. Domain must be `tiktok.com` or `*.tiktok.com`; path must start with `/`; identity cookies must
   be `Secure`; expired cookies are denied.
5. `Defer` means "not captured by default"; it never becomes `Allow` without a policy-version bump
   and a recorded test result.
6. Changing the policy increments `version()`; a stored snapshot with an older version is usable
   for the current run but marked `needs_recapture`.

### 2.7 `SessionProbe` — three-valued, never optimistic

```rust
pub enum Probe { Authenticated, Limited, Challenge, Expired }

#[async_trait]
pub trait SessionProbe: Send + Sync {
    async fn probe(&self, session: &SessionHandle) -> Probe;
}
```

**Invariants**

1. The probe is a single `GET https://www.tiktok.com/foryou` through the account's own client,
   classified by the WAF classifier before parsing.
2. A 1,462-byte `/SlardarWAF/` stub is `Challenge`, **never** `Expired` and never `Authenticated`.
3. `Authenticated` requires a positive user-identity signal in the HTML; until that shape is
   verified with an authorized account, the production map renders `Authenticated` as
   "signed in (limited verification)".
4. The probe never retries on `Challenge`, never mutates headers, never contacts a second route to
   "confirm", and never solves anything.
5. It returns within 15 s or reports `Limited`; it never blocks the UI thread.
6. The fake probe returns a scripted sequence and asserts the state machine's mapping.

### 2.8 `AccountRegistry` — isolation is the contract

```rust
pub trait AccountRegistry: Send + Sync {
    fn active(&self) -> AccountId;
    fn list(&self) -> Vec<AccountSummary>;              // no secrets in the summary
    async fn add(&self, label: &str) -> Result<AccountId, AuthError>;   // reserves a slot
    async fn switch(&self, id: AccountId) -> Result<SessionHandle, AuthError>;
    async fn remove(&self, id: AccountId) -> Result<(), AuthError>;
    fn epoch(&self, id: AccountId) -> u64;
}
```

**Invariants**

1. `active()` is the only account whose jar may be used for a request; there is no
   `jar_for(id)` accessor, so a caller cannot fetch another account's jar by mistake.
2. `switch` bumps the new epoch and invalidates the old one before returning; in-flight responses
   tagged with the old epoch are discarded by the UI.
3. `add` reserves the id **before** any spawn, so two logins cannot claim one slot.
4. `remove` follows the ordered deletion (meta → chunks → profile → cache → history → row) and
   leaves no marker value on disk.
5. `list` returns labels, states, timestamps, and avatar hashes — never a cookie, token, or
   profile URL.
6. The registry is capped at five accounts; `add` beyond the cap returns `AuthError` without
   creating a slot.
7. In the default build the registry has exactly one entry (`AccountId::ANONYMOUS`) and never
   opens the `accounts` table.

---

## 3. Media

### 3.1 `MediaEngine` — synchronous, owned by `PlayerService`

```rust
pub trait MediaEngine: Send {
    fn load(&mut self, source: PlaybackSource) -> Result<(), MediaError>;
    fn play(&mut self) -> Result<(), MediaError>;
    fn pause(&mut self);
    fn seek(&mut self, to: Duration) -> Result<(), MediaError>;
    fn set_volume(&mut self, v: f32);           // 0.0..=1.0, clamped
    fn set_muted(&mut self, muted: bool);
    fn state(&self) -> PlaybackState;
    fn position(&self) -> Duration;
    fn duration(&self) -> Option<Duration>;
    /// Latest presented generation, or None if no frame yet.
    fn take_frame(&mut self) -> Option<FrameRef>;
}
```

**Invariants**

1. `load(PlaybackSource::Unavailable { reason })` returns `Err(MediaError::NoSource)` and leaves
   the previous state intact. It does not panic.
2. `take_frame` is non-blocking and returns the newest complete generation; repeated calls
   without a new frame return `None` (the UI keeps the last texture).
3. `seek` is clamped to `0..=duration`; before a duration is known it is queued, not dropped.
4. Volume is clamped, never `NaN`; `set_volume(0.0)` is equivalent to mute but keeps the level.
5. Dropping the engine stops playback and frees the render context **before** the core
   (`render.h` lifecycle rule).

### 3.2 `FrameSink` — what the UI consumes

```rust
pub struct FrameRef { pub generation: u64, pub size: (u32, u32), pub colour: ColourSpace }

pub trait FrameSink {
    fn publish(&self, frame: FrameRef);
    fn newest(&self) -> Option<FrameRef>;
    fn report_swap(&self);          // maps to mpv_render_context_report_swap
}
```

**Invariants**

1. `publish` never blocks on the consumer (triple buffer, p03).
2. Generations are monotonic; wrap is not a practical concern (`u64`).
3. A `FrameRef` is valid until the next `publish` to the same slot; the UI must copy/bind before
   reusing the slot.
4. `report_swap` is called exactly once per presented frame, or never; inconsistent use is worse
   than none (`render.h`).

### 3.3 `TransferPolicy` — measurable, deterministic

```rust
pub trait TransferPolicy {
    fn plan(&self, item: &TransferInput) -> TransferPlan;
}
pub struct TransferInput {
    pub bytes: Option<u64>, pub bitrate_bps: Option<u64>,
    pub throughput_bps: Option<u64>, pub buffer_secs: f32,
    pub seek: Option<u64>, pub supports_ranges: bool,
}
pub struct TransferPlan { pub mode: Mode, pub first_block: u64, pub block: u64, pub workers: u8 }
```

**Invariants:** pure function (same input → same plan), testable without a network, and the
default for a short clip on a fast link is sequential (`MEDIA_PIPELINE_ARCHITECTURE.md` §3).

---

## 4. Store

```rust
pub trait VideoRepo {
    fn upsert_batch(&self, videos: &[Video]) -> Result<usize, StoreError>;
    fn page(&self, open_id: &OpenId, before: Option<UnixMillis>, limit: u8)
        -> Result<Vec<Video>, StoreError>;
    fn by_id(&self, id: &VideoId) -> Result<Option<Video>, StoreError>;
}

pub trait CursorRepo {
    fn get(&self, open_id: &OpenId, endpoint: Endpoint) -> Result<Option<CursorState>, StoreError>;
    fn set(&self, open_id: &OpenId, endpoint: Endpoint, cursor: CursorState) -> Result<(), StoreError>;
}

pub trait AssetCache {
    fn get(&self, key: &AssetKey) -> Result<Option<CachedAsset>, StoreError>;
    fn put(&self, key: AssetKey, bytes: &[u8], expires_at: Option<UnixSeconds>)
        -> Result<CachedAsset, StoreError>;
    fn evict_to(&self, byte_budget: u64) -> Result<u64, StoreError>;
}
```

**Invariants**

1. `upsert_batch` is one transaction; a partial page is never visible.
2. `page` orders by `create_time DESC` and breaks ties by `id DESC` so paging is stable when two
   videos share a timestamp.
3. `AssetCache::get` returns `None` for an expired entry and deletes it lazily; it never returns
   a stale cover as if fresh.
4. `evict_to` is LRU by `fetched_at`, never evicts the currently displayed item, and returns the
   bytes reclaimed.
5. No repository ever stores a token.

---

## 5. Platform

```rust
pub trait Platform: Send + Sync {
    fn open_external(&self, url: &Url) -> Result<(), PlatformError>;
    fn data_dir(&self) -> &Path;
    fn cache_dir(&self) -> &Path;
    fn set_keep_awake(&self, on: bool) -> Result<(), PlatformError>;
    fn single_instance(&self) -> Result<InstanceGuard, PlatformError>;
    fn reveal_in_folder(&self, path: &Path) -> Result<(), PlatformError>;
}
```

**Invariants:** `open_external` performs a *user-visible* action and is only called from an
explicit user gesture (no pop-ups); `data_dir` is stable across versions; `set_keep_awake` is
idempotent and released on drop.

**Why asynchronous I/O is absent:** every method is fast and OS-bound; making them async would
add `tokio` to `platform` for no benefit.

---

## 6. Command/event bus (replaces the ytm-rs mega-enum)

```rust
pub enum FeedsCommand { Refresh, NextPage, OpenVideo(VideoId), Retry }
pub enum FeedsEvent {
    PageLoaded { items: Vec<Video>, from_cache: bool, has_more: bool },
    RateLimited { retry_at: OffsetDateTime },
    ScopeMissing { scope: String },
    Failed { message: String, retryable: bool },
}

pub enum PlayerCommand { Play(VideoId), Pause, Seek(Duration), SetVolume(f32) }
pub enum PlayerEvent {
    StateChanged(PlaybackState),
    Progress { position: Duration, duration: Option<Duration> },
    Unavailable { reason: UnavailableReason },
    Failed { message: String },
}
```

**Invariants**

1. Each service has its own bounded channel; a stalled UI cannot block the network indefinitely
   (send with `try_send`, drop `Progress` first).
2. `Progress` is coalesced to ≤ 10 Hz before reaching the UI.
3. Events are state snapshots, not deltas: a late subscriber can render from the last event.
4. `Unavailable` is a normal event, not `Failed`.

---

## 7. Error contracts

```rust
#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("not signed in")] NotSignedIn,
    #[error("missing scope: {scope}")] ScopeMissing { scope: String },
    #[error("rate limited until {retry_at}")] RateLimited { retry_at: OffsetDateTime },
    #[error("network error: {0}")] Network(String),           // retryable unless 4xx
    #[error("malformed response (log_id {log_id})")] Malformed { log_id: String },
    #[error("not available through the official API")] Unsupported,
    #[error("invalid argument: {0}")] InvalidArgument(String),
}
```

Rules:

* Every variant is **actionable**: the UI can map each to a distinct message and a distinct next
  step. No catch-all `Other`.
* `Unsupported` is the encoded capability matrix; it is returned, not panicked, in release, and
  `debug_assert!(false)` in debug so a developer sees it immediately.
* `log_id` is carried through from the API envelope because it is the only support handle TikTok
  provides (`TIKTOK_OFFICIAL_API.md` §1.1).

**V2.1 auth errors** (`RUST_AUTH_IMPLEMENTATION.md` §2) follow the same rule with one extra
constraint: a variant may carry **classes and `&'static str` only**. No page text, no cookie value,
no URL with a query string, and no user-supplied string. `SessionBleed` and `AccountMismatch` are
hard stops that require user action, not silent recovery, and are therefore variants rather than
log lines.

---

## 8. Contract testing

| Contract | How it is verified |
|---|---|
| `ContentSource` | fake implementation + recorded fixtures; one `live-api` test per endpoint |
| `TokenStore` | in-memory fake + a keyring test behind `#[ignore]` (CI has no keyring) |
| `TokenBroker` | mock server (wiremock) asserting form fields and rotation |
| `AuthFlow` | p01's scenarios promoted to tests (state mismatch, noise, denial, timeout) |
| `LoginSurface` | a stub surface returning every `LoginOutcome`; p05 for the real child (planned) |
| `SessionStore` | in-memory fake; keyring round-trip/chunk/delete behind `#[ignore]`; p06 (planned) |
| `CookiePolicy` | table tests: every allow name `Allow`, every deny name `Deny`, malformed domain/path/expiry/oversize `Deny` |
| `SessionProbe` | fixture HTML: authenticated-like, anonymous, WAF stub, login redirect → `Authenticated`/`Limited`/`Challenge`/`Expired` |
| `AccountRegistry` | two marker jars, switch, delayed response → header isolation + stale-epoch discard |
| `MediaEngine` | a `NullEngine` for UI tests; a real-engine test gated on `mpv-system` |
| `FrameSink` | p03's generation test (10k frames, every generation observed once) |
| `TransferPolicy` | `proptest`: monotonic in throughput, never plans ranges without `supports_ranges` |
| Repositories | temp-file SQLite, migration up/down, 50k-row page query (p02's workload) |

**Versioning rule:** these traits are internal. If a signature changes, the workspace moves
together; there is no semver promise. The *wire* contract with TikTok is versioned by TikTok and
handled by `serde` tolerance (`TIKTOK_DATA_MODELS.md` §5.1).

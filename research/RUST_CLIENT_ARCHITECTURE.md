# Rust Client Architecture (V2.1)

Authored: 2026-12-14. Supersedes `PROPOSED_ARCHITECTURE.md` (V1), which assumed the official
Developer API was the only data plane. This document describes the architecture implied by the
V2 evidence: **HTML-first reads, unsigned read routes, CDN media, and an explicitly unavailable
attestation capability** — plus the V2.1, opt-in, non-default authenticated mode (`ADR-0015`,
`ADR-0016`) whose browser engine lives in a child process that is destroyed after handoff.

No production code exists. This is the design that the implementation phase would follow if the
scope in `FINAL_RESEARCH_REPORT.md` is approved.

**V2.1 delta (Section 7):** three new crates — `session`, `auth`, `auth-webview` — and one new
build shape (`--features auth-webview`). They are described in §3, §4, §11, §14 and §19. The
default build does not compile them and does not link `wry`/`tao`.

---

## 1. What the evidence changed

| V1 assumption | V2 evidence | Architectural consequence |
|---|---|---|
| The official API is the data plane | The For You sample, a profile object, comments, replies, suggestions and media are reachable **without** it (E02, E03, E15–E17, E19) | The data plane is `web`, not `api`; the official API becomes an optional extra |
| Media cannot be played natively | Progressive MP4 with `Range`, H.264 always present (E19/E20) | A native H.264 player is a v1 feature, not a future one |
| The feed is impossible | A 2-item SSR feed sample is available unsigned (E02/E26) | Ship a real, bounded feed and be honest about pagination |
| Auth is required for a client | Anonymous `ttwid` identity is sufficient for the open reads (E14) | Anonymous-first; no credential handling in v1 |
| Feature gaps are "blocked" | Gated routes answer with **empty bodies**, not permanent refusals (E18) | Model access control as a runtime capability, not a compile-time dead end |

**Non-negotiable constraint.** One component — the request-signing/attestation layer — is treated
as a hard boundary. It is represented as an *unavailable capability* in the type system and is
never implemented, stubbed, faked, or delegated to a plugin (`ADR-0011`).

---

## 2. Design principles

1. **The unavailable is a type.** `Capability::FeedPagination` resolves to
   `Availability::AccessControlled`; no code path can accidentally call it.
2. **One direction of dependency.** `bin → app → {ui, web, media, store, platform}` and, in the
   auth build, `bin → auth-webview → {auth, session}` with `app → {auth, session}`. Everything
   depends on `core`; nothing points back.
3. **The UI thread never blocks.** No `await`, no I/O, no lock held across a frame.
4. **Parse at the edge, model in the middle.** HTML and JSON are untrusted bytes; only `web` sees
   them. `core` sees domain types.
5. **Evidence ids live in comments.** Any parser that depends on an observed shape cites its
   fixture (e.g. `// E20: bitrateInfo[]`). When the shape changes, the citation points at the
   test that must change.
6. **Every boundary is a trait.** `PageSource`, `CommentSource`, `MediaBackend`, `TokenStore`,
   `Platform` are fakeable in tests without a network, GPU, or keyring.

---

## 3. Workspace layout

```
tiktok-rs/
├── Cargo.toml                       [workspace] members + workspace.dependencies
├── rust-toolchain.toml              pinned stable
├── deny.toml                        licence allow-list; GPL denied
├── crates/
│   ├── tiktok-rs/                   binary: wiring, CLI, single instance, updater
│   ├── core/                        domain types, capability model, traits, errors (no I/O)
│   ├── app/                         services: feed, profile, comments, search, player, cache policy
│   ├── web/                         the only crate that talks to tiktok.com:
│   │                                HTML fetch, island extraction, route clients, oEmbed
│   ├── parser/                      pure functions: island → JSON, HTML → metadata, WebVTT
│   ├── media/                       container, decode, fetch, scheduler, surface (the only unsafe)
│   ├── store/                       SQLite repositories, migrations, asset cache
│   ├── session/                     V2.1: snapshot, cookie policy, keyring store, registry, jars
│   ├── auth/                        V2.1: login state machine, LoginSurface/SessionProbe traits
│   ├── auth-webview/                V2.1: wry + tao child process (feature auth-webview only)
│   ├── ui/                          egui shell + widgets + view models (no I/O)
│   ├── platform/                    OS glue: keyring (chunked), paths, opener, power, DPI, jobs
│   └── telemetry/                   tracing, redaction, local metrics ring
└── tests/                           cross-crate tests; fixtures only, `live` feature gated
```

`session`, `auth` and `auth-webview` are conditional members: the first two compile always but are
inert in the default build (the account table is never opened, the policy is never invoked), while
`auth-webview` is an optional member gated by the `auth-webview` feature and is the **only** crate
in the workspace allowed to depend on `wry`/`tao` (`RUST_AUTH_IMPLEMENTATION.md` §1).

**Why `parser` is separate from `web`:** the island/HTML/WebVTT parsers are the highest-churn,
highest-risk code. Separating them means they can be fuzzed and golden-tested without a socket,
and `web` stays a thin transport layer.

**Why `core` has no async and no I/O:** the capability matrix becomes unit-testable. A
`FakePageSource` returning `Availability::AccessControlled` proves the UI degrades correctly, with
no network and no timing.

---

## 4. The capability model

```rust
// core/capability.rs
pub enum Capability {
    FeedSample, FeedPagination, FollowingFeed, SearchResults, SearchSuggestions,
    ProfileMetadata, ProfileGrid, ItemDetail, Comments, Replies, Captions,
    Playback, OEmbed, Navigation, AnonymousSession, SignedInSession,
    Like, Follow, CommentPublish, ShareLink, ShareDm, Notifications, Dm, Live, Drm,
    // V2.1 — auth build only; present in the enum always so the UI can explain them
    WebViewLogin, AccountSwitch, SessionPersistence,
}

pub enum Availability {
    Available,
    Limited(&'static str),          // e.g. "sample only, 2 items"
    AccessControlled(Barrier),      // barrier is documented evidence, not a retry hint
    Unverified(&'static str),
    Unavailable(&'static str),      // e.g. DRM: refuses by policy
}

pub trait CapabilityMap {
    fn availability(&self, c: Capability) -> Availability;
}
```

Rules:

* `AccessControlled` carries the **barrier id** (`B2`, `B4`, …) from
  `ACCESS_CONTROL_AND_LIMITATIONS.md`; the UI renders the explanation from that id.
* There is **no** `Availability::RetryWithSignature` and no signing trait in the crate graph.
  Adding one is an architectural change requiring a new ADR and explicit human approval.
* `Unavailable` is used for DRM and for anything the project refuses by policy. It is distinct
  from `AccessControlled`, which is a property of TikTok's edge.

**UI consequence:** every surface asks the map before rendering an action. A like button is
`Disabled(AccessControlled(B2+B4))` with a tooltip, never a button that fails on click.

**V2.1 auth rows.** In the default map, `WebViewLogin` and `AccountSwitch` are
`Unavailable("authenticated build only")` and `SessionPersistence` is
`Unavailable("anonymous build keeps only ttwid")`. In the `auth-webview` build they become
`Limited` with the honest state text (`AUTHENTICATION_ARCHITECTURE.md` §4.7). Crucially,
`SignedInSession` becomes `Limited` while `Like`, `Follow`, `CommentPublish`, `Notifications`, `Dm`,
`FeedPagination` and `SearchResults` stay `AccessControlled`: **signing in does not flip a gated
row**, because attestation is independent (E18). A build that flips those rows on sign-in fails the
capability test in §14.

---

## 5. Data flow

### 5.1 Cold start

```
1. parse CLI (--safe-mode, --reset-cache, --version); no --login
2. single-instance lock; forward argv and exit if another instance
3. load config + window geometry
4. open SQLite; run migrations transactionally
5. open the HTTP client (cookie jar in memory, persisted only as ttwid if enabled)
6. spawn app runtime; start a background "session probe" (GET /foryou, WAF-checked)
7. build UI; render the cached feed immediately (no spinner on a warm start)
8. lazy: create the media backend only when a playable item is selected
```

Step 6 is a *probe*, not a login. It establishes whether the edge currently serves HTML or the
challenge stub (E01); the result is a state, not a retry loop.

### 5.2 Feed open

```
UI "For You" ──► FeedService::open
                   ├─ store.latest_sample()  → render immediately if fresh (< 6 h)
                   └─ web.get("/foryou")
                        ├─ WafChallenge(1462 B, SlardarWAF) → Availability::AccessControlled(B1)
                        ├─ 200 HTML → parser::island(html)
                        │     ├─ scopes: app-context, biz-context, i18n, a-b (E07–E10)
                        │     └─ webapp.foryou.video.itemList[] (E02)
                        ├─ model::Item::from_island (tolerant serde)
                        ├─ store.upsert_items + upsert_authors
                        └─ emit FeedLoaded { items, source: SsrSample }
```

The feed is a **snapshot**, not a stream. When the sample is exhausted, the UI shows an explicit
end state with "open in browser" and, if signed-in mode ever exists, a refresh. It does not
fabricate pages and does not loop the same two items silently (E26 shows the sample is stable;
looping would look like a bug, not a feed).

### 5.3 Comments

```
open panel ──► CommentService::page(aweme_id, cursor=0)
                 └─ web.get("/api/comment/list/", aweme_id, count=20, cursor)
                      ├─ 200 JSON (E15) → parse → store → emit
                      └─ empty/4xx → Availability::AccessControlled(B2)
```

Pagination is driven by `has_more`, never by `total` (E15 shows `total: 2424` but 5 per page).
Replies use `/api/comment/list/reply/` with `comment_id` and `cursor` (E16); two levels only.

### 5.4 Profile

```
/@handle ──► ProfileService::load(handle)
               ├─ store.profile(handle) (fresh < 24 h) → render header
               └─ web.get("/@handle")
                    ├─ 200 + webapp.user-detail (E03) → user/stats/statsV2 → cache
                    └─ WAF / no scope → Availability::AccessControlled(B1/B5)
```

The grid is a separate capability (`ProfileGrid`) and is `AccessControlled(B2)` even when the
header loads. That distinction is visible in the UI: the header is real, the grid panel says why
it is empty.

### 5.5 Playback

```
select item ──► PlayerService::play(item_id)
                  ├─ store.item(item_id) → bitrateInfo[] (E20)
                  ├─ abr.pick(variants, measured_throughput, decoder_set)
                  ├─ media.fetch.prefix(url)  → ftyp+moov+first GOP
                  ├─ media.decode.open(variant) → VideoBackend
                  └─ FrameReady(texture_id, pts) → UI uploads to the 9:16 stage
```

Media URLs are treated as **bearer credentials**: they are not logged, not shared across items,
and not persisted beyond their observed expiry (`x-expires`). See `SECURITY_RESEARCH.md` S5.

---

## 6. Transport layer (`web`)

* One `reqwest::Client`, HTTP/2, connection pooling, gzip/br.
* **No browser impersonation beyond a truthful User-Agent.** The observed open routes did not
  require a spoofed UA, `sec-ch-ua`, or referer (E15–E19). Adding them would be evasion, not
  compatibility.
* **Cookie jar:** `ttwid` and `tt_csrf_token` are ordinary cookies (E14). The jar is in memory;
  `ttwid` may be persisted (it is an anonymous device id) only if the user enables "keep signed
  out state". No cookie is ever exported or displayed.
* **WAF detection is a first-class result**, not an error string:

```rust
pub enum Fetch {
    Html(String),
    Json(serde_json::Value),
    Challenge { bytes: usize },   // matches 1_462 + SlardarWAF marker (E01)
    Empty,                        // 0 bytes: the silent gate (E18)
    Http(reqwest::StatusCode),
}
```

Detection logic: `content-length == 1462` **and** body contains `SlardarWAF` and `#wci`/`#cs`.
That is a *classification* of a response the edge chose to send; it is not a solver, and the
client never executes `dd9808.js`.

* **Limits:** 8 MiB JSON cap, 4 MiB HTML cap, 30 s timeout, 5 redirects, same-host or
  allow-listed CDN hosts. A response over the cap is rejected, not buffered.
* **Rate policy:** a token bucket per route class (HTML, JSON, media), conservative defaults
  (e.g. 1 req/s HTML, 4 req/s JSON, 8 concurrent media ranges), exponential backoff on 5xx and
  transport errors only. `429`/`403` is surfaced, never retried in a loop. This is a compliance
  control as much as a politeness one.

---

## 7. Parsing layer (`parser`)

### 7.1 Island extraction

The island is a `<script id="__UNIVERSAL_DATA_FOR_REHYDRATION__" type="application/json">`
element whose text is a JSON document with `__DEFAULT_SCOPE__` (E07). Requirements:

1. Locate by `id`, not by script order (E12: ~60 scripts per page).
2. Extract the raw text without HTML-decoding it twice.
3. Cap at 4 MiB and reject nesting depth > 128.
4. `serde_json::from_str::<Value>` first, then typed extraction per scope. A missing scope is
   `Availability::Limited`, not a parse failure.
5. Never interpret HTML inside JSON strings.

### 7.2 Typed models

* `#[serde(default)]` everywhere; unknown keys ignored (TikTok adds keys continuously).
* Numbers arrive as strings at large magnitudes (`statsV2`, `DataSize`, `FileCs`); use a
  `de_string_or_number` helper (E15, E20).
* Timestamps: `createTime` is seconds; cursors are usually milliseconds. Keep the distinction in
  the type (`Seconds` vs `Millis`) rather than in a comment.
* The wire types live in `web::model`; `core` types are converted at the boundary so a schema
  change cannot ripple into the UI.

### 7.3 Test fixtures

Every parser test uses a saved fixture from `research/fixtures/web/`:

| Fixture | Parser test |
|---|---|
| `foryou.body.txt` | island extraction, scope set, 2 items |
| `foryou_island.json` | app-context/biz-context/i18n shapes |
| `profile_user-detail.json` | user/stats/statsV2, empty itemList |
| `api/comment_list_*.json` | comments, cursor, `has_more` |
| `api/comment_reply.json` | two-level replies |
| `api/suggest_*.json` | suggestion list |
| `root_browser.body.txt` | WAF classification exactly 1,462 bytes |
| `oembed.body.txt` | oEmbed fields |

No test opens a socket. A separate `live` feature runs the same parsers against live responses
and is off by default.

---

## 8. Storage (`store`)

SQLite (bundled) for records, files for blobs.

| Table | Key | Content |
|---|---|---|
| `items` | `id TEXT` | raw JSON + normalised columns (author, create_time, stats) |
| `authors` | `sec_uid TEXT` | profile JSON, `unique_id`, avatars, last_seen |
| `comments` | `cid TEXT` | comment JSON, `aweme_id`, parent `cid`, cursor order |
| `profiles` | `unique_id TEXT` | user-detail JSON, fetched_at |
| `cursors` | `(scope, key)` | server cursor + `has_more` |
| `assets` | `hash TEXT` | file path, bytes, kind (cover/avatar/media-prefix), expires_at |
| `history` | `item_id` | watched_at, position_ms (local only, clearable) |
| `capabilities` | `capability TEXT` | last observed availability + evidence id + timestamp |

Rules:

* One writer connection behind a mailbox; reads from a small pool.
* `INSERT … ON CONFLICT(id) DO UPDATE` for every upsert; a refresh never duplicates.
* The raw JSON is kept so a parser fix can re-derive columns without refetching.
* `PRAGMA foreign_keys=ON`; migrations in a transaction with `user_version`.
* A corrupt DB is renamed `*.corrupt` and recreated; never silently deleted.

**Why SQLite and not JSON files:** V1's p02 measured a 25× cold-start penalty and a 7× per-author
query penalty for a JSON document at 50k records. ytm-rs's files-only cache is right for a music
queue and wrong for a feed (`YTM_RS_ARCHITECTURE_AUDIT.md` A10/A11).

---

## 9. Media (`media`)

The module plan is in `NATIVE_MEDIA_ARCHITECTURE.md` §11; this section only fixes the interfaces.

```rust
pub trait VideoBackend: Send {
    fn configure(&mut self, params: &TrackParams) -> Result<(), MediaError>;
    fn decode(&mut self, sample: &[u8], pts: Duration) -> Result<Vec<Frame>, MediaError>;
    fn flush(&mut self);
}

pub struct Frame { pub pts: Duration, pub image: ColorImage, pub colour: ColourSpace }

pub trait FrameSink: Send {
    fn push(&mut self, frame: Frame) -> bool;  // false = queue full, drop
    fn take_due(&mut self, now: Duration) -> Option<Frame>;
}
```

* v1 backend: `openh264` (H.264), software YUV→RGB, `egui::ColorImage`.
* `VideoBackend` exists so `libmpv` (LGPL) can be added for HEVC/hardware without touching the UI
  (`ADR-0013`).
* The media crate never constructs a TikTok URL; it receives a `MediaSource` from `app`.
* The media crate is the only place with `unsafe` (FFI to the codec, if the binding needs it).

---

## 10. UI (`ui`)

* `egui`/`eframe` + `glow` for v1. The reference implementation's entire visual system is egui
  (E23–E24); reproducing it in a different framework would be an unproven rewrite. This reverses
  V1's Slint decision; see `ADR_0002_YTM_RS_UI_REUSE.md`.
* The UI is split into `shell`, `feed`, `stage`, `comments`, `profile`, `search`, `settings`,
  `widgets`, `theme`.
* State: one `AppState` per surface; commands and events are typed per domain (not one mega-enum,
  the ytm-rs mistake — `YTM_RS_ARCHITECTURE_AUDIT.md` A3/A4).
* The video is an `egui::TextureHandle` drawn into a letterboxed 9:16 `stage`; chrome is drawn
  over it with the glass system.
* Images: decode on a worker, upload at display size, cap decoded pixels (S6/S14).
* No `reqwest`, `rusqlite`, or `openh264` in this crate's dependency graph; enforced by
  `cargo tree` assertions.

---

## 11. Threads

| Thread | Count | Owns |
|---|---|---|
| UI / event loop | 1 | egui, presentation, texture upload |
| tokio workers | cores, capped 8 | HTTP, HTML/JSON parse offload |
| blocking pool | ≤ 4 | SQLite writes, file I/O |
| decode | 1 | `VideoBackend`, ISO-BMFF parse |
| range fetch | 1–2 | media byte windows |
| audio | 1 | AAC decode + `cpal` output (clock) |
| login child | 0–1 process | `tao` event loop + `wry` WebView; exits after handoff |

Rules: the UI thread never waits on another thread; the decode thread owns the decoder and never
touches the database; the audio clock is the playback clock once started. The login child is a
**separate process**, not a thread: the main process never initialises GTK, winit, or a WebView, and
the child holds no player, store, or UI state.

---

## 12. Error model

```rust
pub enum AppError {
    Web(WebError),          // Challenge, Empty, Http, Malformed, TooLarge
    Parse(ParseError),      // IslandMissing, ScopeMissing, Shape
    Media(MediaError),      // NoVariant, Decode, Expired, Stalled
    Store(StoreError),
    Policy(PolicyError),    // UnsupportedCapability(Capability)
}
```

`PolicyError::UnsupportedCapability` is the runtime expression of the capability matrix. It is
asserted in debug builds when code asks for a capability marked `AccessControlled`; in release it
becomes a clean, explainable state. This is how the research finding is enforced rather than
documented.

---

## 13. Testing strategy

| Layer | Test kind | Network |
|---|---|---|
| `parser` | fixture golden tests + fuzz targets (`cargo fuzz`) | none |
| `web` | `wiremock`/local mock server; WAF stub fixture; timeout/oversize tests | loopback only |
| `store` | in-memory SQLite; migration tests; corrupt-file recovery | none |
| `media` | recorded MP4 prefix + first GOP; decode hash; seek table tests | none |
| `app` | fake sources; capability-degradation tests | none |
| `ui` | screenshot tests (egui snapshot) for empty/limited/error states | none |
| `live` (off) | manual, rate-limited, anonymous; never in CI | yes |

**WAF fixture test:** feed the 1,462-byte stub to `web::classify` and assert
`Fetch::Challenge { bytes: 1462 }`. This prevents a future refactor from treating the challenge
as a successful page — the single most likely regression.

---

## 14. CI invariants (policy as code)

1. `cargo tree -p core` lists no internal crate; `-p ui` lists no `web`/`store`/`media`, and no
   `auth-webview`/`tao`/`wry`.
2. `rg -i "x-bogus|x-gnarly|msToken|webmssdk|signature" crates/` fails the build outside a
   documentation comment allow-list **and** the `session` deny-list constant and its policy tests.
3. `rg -i "captcha|arkose|hcaptcha|recaptcha|turnstile" crates/` fails outside
   `ACCESS_CONTROL` docs.
4. `cargo deny check licenses` denies GPL-2.0/3.0; allows the chosen permissive set + LGPL media
   only if a media backend is enabled.
5. `cargo audit` and `cargo udeps` on every PR.
6. `cargo fuzz` smoke run for `parser` on a schedule.
7. A test asserts `Capability::FeedPagination` is `AccessControlled` in the default map; changing
   that requires editing the test and a new ADR.
8. **(V2.1)** `cargo tree -p tiktok-rs --no-default-features` lists neither `wry` nor `tao`, and
   `-p tiktok-rs --features auth-webview` lists both *only* through `auth-webview`.
9. **(V2.1)** `rg -i "wry|tao|webview|webkit|webview2|chromium" crates/ --glob '!crates/auth-webview/**'`
   fails the build.
10. **(V2.1)** A `session` unit test asserts every name in the attestation deny-list is rejected by
    `CookiePolicy`, and every allow-listed name is accepted. Adding a deny-listed name to the
    allow-list is a test failure, not a review note.
11. **(V2.1)** A test asserts that switching `SignedInSession` to `Limited` leaves `Like`,
    `Follow`, `CommentPublish`, `FeedPagination` and `SearchResults` `AccessControlled`.
12. **(V2.1)** `rg "password|passcode|otp|verification_code|cookie_paste" crates/ui/auth*` fails
    except inside the allow-listed consent-copy string file.
13. **(V2.1)** A test asserts the default build has exactly one cookie jar and never opens the
    `accounts` table.

Invariants 2 and 9 are the mechanical form of `ADR-0011`. They are deliberately blunt: a false
positive is cheap, and a signing implementation or an accidental engine dependency that slips in is
not.

---

## 15. Startup and shutdown

Shutdown order matters: stop the player, drop the render context/backend, flush the store, then
exit. The UI never blocks shutdown on a network request; in-flight requests are cancelled.

The anonymous build holds no secret. In the opt-in `auth-webview` build, the keyring is opened
lazily, only when the user explicitly chooses to sign in (`ADR-0015`), and a Linux host without a
Secret Service refuses to persist rather than falling back to plaintext. The login child never
survives the handoff: the parent closes the window, waits a grace period, then kills the process
tree, deletes the per-account profile directory, and only then loads the snapshot.

---

## 16. What this architecture deliberately does not contain

* No web engine in the default build, no `<video>`, no iframe host, no CEF/WebView for content.
* No request signing, no WAF solver, no CAPTCHA interaction, no clearance-cookie replay.
* No credential collection, no cookie export, no session-transfer UI.
* No feed/search/profile-grid emulation that pretends to work when the capability is gated.
* No plugin system, no scripting, no external-binary fallback (`yt-dlp`-style).
* No ytm-rs source. Patterns only (`YTM_RS_REUSE_FEASIBILITY.md`).

**V2.1 clarification.** The opt-in `auth-webview` build *does* link a browser engine, but only as
a **login surface in a child process**, never as the product UI: it renders TikTok's page, hands
off identity cookies, and exits (§19). It contains no signing, no challenge code, and no page
automation, so the bullets above still describe it except for the literal presence of an engine.
The default build remains engine-free, which is why the boundary grep is scoped rather than
deleted (§14).

Each omission maps to a row in `TECHNICAL_FEASIBILITY_MATRIX.md`, a barrier in
`ACCESS_CONTROL_AND_LIMITATIONS.md`, and, where relevant, a clause in
`LEGAL_AND_COMPLIANCE.md`.

---

## 17. Module plan (first implementation milestone)

| Crate | Files | First milestone |
|---|---|---|
| `core` | `capability.rs`, `model.rs`, `error.rs`, `traits.rs` | capability map + domain types |
| `parser` | `island.rs`, `html.rs`, `vtt.rs` | island + 2-item extraction from fixture |
| `web` | `client.rs`, `classify.rs`, `routes/{foryou,profile,comment,suggest,oembed}.rs` | `/foryou` → 2 items |
| `store` | `db.rs`, `migrations/`, `repo/{items,authors,comments,assets}.rs` | items/authors round-trip |
| `media` | `container/iso_bmff.rs`, `track.rs`, `decode/h264.rs`, `fetch.rs`, `scheduler.rs`, `surface.rs` | first frame from a recorded prefix |
| `app` | `feed.rs`, `comments.rs`, `profile.rs`, `player.rs` | feed + comments services |
| `ui` | `shell.rs`, `feed.rs`, `stage.rs`, `comments.rs`, `widgets.rs`, `theme.rs` | 9:16 stage + glass rail |
| `platform` | `paths.rs`, `opener.rs` | app-data + open-in-browser |

Estimated first milestone: a window that shows the two real For You items, plays them natively,
and opens the real comment thread — with everything else visibly and honestly unavailable.

**Auth crates are not in the first milestone.** `session`, `auth` and `auth-webview` are added in
Phase 8 (`IMPLEMENTATION_ROADMAP.md` §9A), after `ADR-0015`/`ADR-0016` acceptance, counsel, and
authorized-account tests. Their module plan is `RUST_AUTH_IMPLEMENTATION.md` §13.

---

## 18. Why this is the right shape

The V2 evidence says the product is **90 % ordinary client work and 10 % a boundary**. This
architecture spends its complexity on the 90 % (parsing, caching, media, UI) and makes the 10 %
structural: one enum, one error, one CI grep, one ADR. If TikTok's edge changes, the parsers and
the capability map absorb the change. If an authorised path appears, it is a new `PageSource`
implementation, not a redesign.

That is the test of the architecture: **new capability should be an implementation, not a
rewrite.**

---

## 19. Authentication and multi-account (V2.1)

This section is a summary. The authoritative design is `LOGIN_FLOW_ARCHITECTURE.md`,
`SESSION_MANAGEMENT_DESIGN.md`, `RUST_AUTH_IMPLEMENTATION.md`, and `ADR-0015`/`ADR-0016`. It exists
here so the crate graph, thread model, and CI rules above are not read in isolation.

### 19.1 Dependency shape

```
tiktok-rs ──► app ──► auth ──► session ──► platform
    │           │                              │
    └──► auth-webview ──► auth, session ───────┘
ui ──► session (types only)        web ──► session (SessionHandle only)
```

Forbidden edges: `core → session/auth/web`; `session → auth`; `ui → auth-webview/platform`;
`web → auth`; and `wry`/`tao` from any crate other than `auth-webview`. These are invariants 9 and
13 in §14.

### 19.2 Process and thread model

The main process owns the egui loop, the tokio runtime, the store, the media pipeline, and exactly
one **active** `SessionHandle`. It never owns a WebView. The login child is spawned as
`current_exe() auth-login --account <uuid> --profile <dir>`, runs its own `tao` event loop and
`wry` view, and exits with a typed status after writing the snapshot to the keyring. One login at a
time; the registry serialises requests.

### 19.3 Data flow at handoff

```
TikTok page in child WebView
   └─► platform cookie store ─► CookiePolicy.filter ─► sealed snapshot
                                                          │
                              keyring-direct (default) ───┤
                              ephemeral pipe (opt-in) ────┘
                                                          ▼
main: SessionStore.load → SessionHandle → per-account reqwest::Client + Jar
      → native requests → WAF classifier → parser → UI (epoch-checked)
```

Cookie values never cross the default IPC path, never enter SQLite, and never appear in logs. The
WebView is gone before the first native authenticated request is issued.

### 19.4 Invariants this architecture adds

1. The default build has one jar, no account table access, and no engine.
2. One active decrypted session at a time; switching zeroizes the previous one and bumps the epoch.
3. Every request/response is tagged `(account_id, epoch)`; stale responses never paint the UI.
4. Each account has its own jar, client, keyring namespace, cache namespace, and disposable login
   profile; there is no shared jar or manually assembled `Cookie` header.
5. Capture is identity-only; the attestation deny-list is compiled in and CI-tested.
6. The login child deletes its profile on every exit path; the parent sweeps stale profiles on start.
7. `SignedInSession` may become `Limited`; gated capabilities remain `AccessControlled`.

### 19.5 Why this does not become a browser wrapper

The engine's lifetime is bounded by one login and its only output is a filtered cookie snapshot.
There is no persistent browser, no embedded TikTok UI, no page automation, and no route that keeps
the engine alive to serve content. If a future change wants the engine for anything other than
login, it is a different product and requires a new ADR (§16).

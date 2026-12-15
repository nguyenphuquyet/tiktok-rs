# Phase 0 — Architecture Reconciliation

Authored: 2026-12-14. Status: **approved for Phase 0 execution** by the Phase 0 master prompt.
This document resolves the differences between the V1 workspace sketch, the V2/V2.1 research
architecture, and the Phase 0 scope before any crate is treated as authoritative.

No research document is edited by this reconciliation. Where a research document and the Phase 0
roadmap disagree, the disagreement and the resolution are recorded here.

---

## 1. Authority order

1. `research/decisions/ADR-0011`–`ADR-0016` (accepted constraints).
2. `research/IMPLEMENTATION_ROADMAP.md` (phase scope and entry/exit gates).
3. `research/RUST_CLIENT_ARCHITECTURE.md` (end-state crate graph and process model).
4. `research/CRATE_DEPENDENCY_GRAPH.md` §7 (V2.1 addendum).
5. `research/RUST_AUTH_IMPLEMENTATION.md` (auth design; status "design only").
6. Interface contracts and data models.
7. This document (Phase 0 interpretation).

A lower item may not widen a higher item. If this document appears to do so, this document is
wrong and the affected implementation is stopped.

---

## 2. Original proposed architecture (V1)

The V1 sketch in `PROPOSED_ARCHITECTURE.md` / `CRATE_DEPENDENCY_GRAPH.md` proposed:

```text
crates/
├── core/
├── parser/
├── web/
├── app/
├── store/
├── media/
├── ui/
├── platform/
└── telemetry/

apps/
└── desktop/
```

It also carried an `api` crate in parts of V1, an OAuth token broker, and a `SessionService`.
The official Developer API was treated as the data plane.

---

## 3. Architecture found in the research (V2 / V2.1)

V2 replaces the API-first shape with an **HTML-first data plane** and adds the opt-in
authentication design:

```text
tiktok-rs/
├── Cargo.toml
├── crates/
│   ├── tiktok-rs/          binary (CLI, wiring)
│   ├── core/               domain, capability model, errors; no I/O
│   ├── app/                services; wires parser + web
│   ├── web/                the only TikTok transport; WAF classifier
│   ├── parser/             pure island/HTML/JSON parsing
│   ├── media/              container/decode/fetch/scheduler/surface
│   ├── store/              SQLite; no secrets
│   ├── session/            V2.1: snapshots, cookie policy, keyring store, registry
│   ├── auth/               V2.1: login state machine, LoginSurface/SessionProbe
│   ├── auth-webview/       V2.1: wry + tao child process, feature-gated
│   ├── ui/                 egui shell/widgets; no I/O
│   ├── platform/           OS glue (paths, opener, keyring, process/job control)
│   └── telemetry/          tracing + redaction
├── spikes/                 throwaway Phase 0 measurements
└── tests/fixtures/         read-only copies of research fixtures
```

The binary lives at `crates/tiktok-rs`, not `apps/desktop`. This is the layout in
`RUST_CLIENT_ARCHITECTURE.md` §3; the V1 `apps/desktop` path has no V2 authority.

There is **no `api` crate** in V2. The two responsibilities are split:

* `web` — transport, host allow-list, WAF classification, route construction;
* `parser` — pure island/HTML/JSON parsing, fuzzable without a socket.

The official API becomes an optional future capability, not a crate.

---

## 4. Conflicts found and their resolutions

| # | Conflict | Sources | Resolution |
|---|---|---|---|
| C1 | `api` crate vs `web` + `parser` | V1 graph vs `RUST_CLIENT_ARCHITECTURE.md` §3, `CRATE_DEPENDENCY_GRAPH.md` §7 | V2 wins. **No `api` crate.** |
| C2 | `apps/desktop` vs `crates/tiktok-rs` | V1 sketch vs V2 layout | V2 wins. Binary at `crates/tiktok-rs`. |
| C3 | `session`/`auth` "compile always" vs "added in Phase 8" | `RUST_CLIENT_ARCHITECTURE.md` lines 77–80 vs lines 513–514 and `IMPLEMENTATION_ROADMAP.md` §9A | Phase 8 wins for Phase 0. See §5. |
| C4 | OAuth token broker / `SessionService` / `TokenStore` as Phase 0 interfaces | V1 `INTERFACE_CONTRACTS.md` vs V2.1 | **Absent from Phase 0.** No token broker, no token store, no OAuth client. |
| C5 | `spikes/*` as default workspace members | Not specified in research | Members but **not default members**. They must not be compiled by `cargo test`/`cargo clippy`. |
| C6 | `platform → core` forbidden by V1 graph | `CRATE_DEPENDENCY_GRAPH.md` §1 | Enforced in Phase 0: `tiktok-platform` has no internal dependencies. |
| C7 | `store`/`media` depending on `core` before they need domain ids | V2 end-state graph | Phase 0 crates declare only what they use; the edge is added when the code needs it, not speculatively. |

---

## 5. Decision: `session`, `auth`, `auth-webview` are deferred to Phase 8

**Decision:** Phase 0 does **not** create `crates/session`, `crates/auth` or
`crates/auth-webview`. No login flow, token acquisition, session renewal, cookie capture,
credential storage or browser engine exists in the Phase 0 workspace.

**Reasons (all from the research, not preference):**

1. `ADR-0015` and `ADR-0016` are **Proposed**, not accepted. `IMPLEMENTATION_ROADMAP.md` §9A makes
   their acceptance the first entry gate for Phase 8.
2. `RUST_AUTH_IMPLEMENTATION.md` line 3: "No crate, module, type, or function in this document exists
   in the workspace." It is an implementation plan, not a Phase 0 deliverable.
3. Phase 8 requires counsel, authorized test accounts, and p05/p06 prototype results. None exist.
4. The authenticated build is opt-in, non-default, and compile-time gated. Adding skeleton crates
   now would either (a) compile secret-handling code before its gates, or (b) add dead crates that
   pretend the design is implemented.
5. `RUST_CLIENT_ARCHITECTURE.md` lines 77–80 describe the **end state after Phase 8** ("conditional
   members: the first two compile always"). Lines 513–514 and the roadmap are explicit that they
   are added in Phase 8. The two statements are reconciled as: *after Phase 8*, the crates compile
   always but are inert; *before Phase 8*, they do not exist.

**Compatibility commitments for the future integration** (so Phase 8 does not force a Phase 0
rewrite):

* `tiktok-core::Capability` already contains `WebViewLogin`, `AccountSwitch`,
  `SessionPersistence`. The default map marks them `Unavailable`; `AuthCapabilityMap` marks login
  and switching `Limited` and is unit-tested. That map is **presentation data**, not auth code.
* `tiktok-core` remains secret-free. A future `session` crate owns secrets; `core` will carry only
  opaque `AccountId`/state enums if needed.
* `tiktok-web::Fetch` and `classify` do not know about sessions. A future `web → session` edge will
  accept a `SessionHandle` and attach its own jar; the classifier signature stays unchanged.
* `tiktok-ui` consumes only `tiktok-core`; a future account switcher will consume `session` **types
  only**, preserving the forbidden edge `ui → auth-webview`.
* No `SessionService`, `TokenStore`, `AuthFlow` or cookie-injection API is introduced in Phase 0.
* The future edges are exactly those in `CRATE_DEPENDENCY_GRAPH.md` §7.1; none are pre-created.

**What Phase 0 must not do:** no WebView dependency, no keyring, no cookie capture, no login
command, no credential widget, no feature flag named `auth-webview`. A CI grep enforces the engine
and credential exclusions.

---

## 6. Final Phase 0 crate list

| Crate directory | Package | Role in Phase 0 | Internal dependencies |
|---|---|---|---|
| `crates/tiktok-core` | `tiktok-core` | Capability model, barriers, policy errors | none |
| `crates/tiktok-parser` | `tiktok-parser` | Island extraction, feed/comment types, tolerant deserializers | none |
| `crates/tiktok-web` | `tiktok-web` | `Fetch`, WAF classifier, host allow-list, reqwest client | none (Phase 0) |
| `crates/tiktok-app` | `tiktok-app` | Feed service, fetch→state mapping | `core`, `parser`, `web` |
| `crates/tiktok-store` | `tiktok-store` | SQLite schema, item/author/meta repositories | none (Phase 0) |
| `crates/tiktok-media` | `tiktok-media` | `Variant`, `Codec`, frame types, variant selection, `VideoBackend` trait | none (Phase 0) |
| `crates/tiktok-ui` | `tiktok-ui` | Routes, shell, design tokens, capability presentation (external `egui`) | `core` |
| `crates/tiktok-platform` | `tiktok-platform` | `AppPaths`, directory creation, instance lock, browser launcher | none |
| `crates/tiktok-telemetry` | `tiktok-telemetry` | subscriber init, cookie/query redaction | none |
| `crates/tiktok-rs` | `tiktok-rs` | binary, desktop shell host, CLI integration tests | `app`, `core`, `media`, `parser`, `platform`, `telemetry`, `ui` |
| `spikes/spike-island` | `spike-island` | Spike E | `parser` |
| `spikes/spike-decode` | `spike-decode` | Spike A | external `openh264` |
| `spikes/spike-egui` | `spike-egui` | Spike B | external `eframe`, `egui` |
| `spikes/spike-pager` | `spike-pager` | Spike C | none |
| `spikes/spike-frost` | `spike-frost` | Spike D | none |

`session`, `auth`, `auth-webview` are **not members**. `spikes/*` are members but excluded from
`default-members`, so the default build and test commands never compile `openh264` or `eframe`.

---

## 7. Dependency boundaries and enforcement

Allowed internal edges after Phase 1:

```text
tiktok-rs → app, core, media, parser, platform, telemetry, ui
app       → core, parser, web
web       → (none)
store     → (none)
media     → (none)
ui        → core
platform  → (none)
parser    → (none)
telemetry → (none)
core      → (none)
```

Forbidden edges (checked by `scripts/check-boundaries.sh` and in CI):

| Edge | Reason |
|---|---|
| `core → any internal` | domain stays I/O-free and secret-free |
| `ui → web/store/media/platform` | UI performs no I/O |
| `ui → app/tiktok-rs` | no cycles; UI is a leaf below the binary |
| `parser → web/store/media/app` | parser is pure |
| `web → parser/app/store/media/ui` | transport does not parse, persist or render |
| `media → web/store/app/ui` | engine does not fetch or persist |
| `store → web/parser/app/media/ui` | persistence is a sink |
| `platform → any internal` | OS glue stays reusable |
| `telemetry → any internal` | telemetry must not see domain secrets |
| any crate → `wry`/`tao` | browser engine is Phase 8 only |
| any crate → signing/`msToken` generator | `ADR-0011` |

`tiktok-web` is the **only** crate that constructs a reqwest client. `tiktok-rs` does not perform
network I/O in Phase 0. The mock server is test-only (`wiremock` dev-dependency).

---

## 8. Capability map reconciliation

The research matrix has 28 rows after V2.1. Phase 0 compiles all 28 into
`Capability::ALL`, including the three auth rows, so the UI can explain them. The default map:

* observed anonymous reads → `Available` or `Limited`;
* attestation-gated routes → `AccessControlled(B2)`;
* authenticated routes → `AccessControlled(B4)`;
* DRM → `Unavailable` (policy refusal, not a retry);
* auth rows → `Unavailable("authenticated build only")`.

`AuthCapabilityMap` exists only to test the Phase 8 presentation contract: signing in turns
`SignedInSession` into `Limited`, but **must not** turn `Like`, `Follow`, `CommentPublish`,
`FeedPagination` or `SearchResults` into available. No auth runtime code exists.

Unknown capabilities are not representable: `Capability` is a closed enum. A new capability
requires a new variant and a test; it cannot default to "available". This is the strongest form of
"unknown defaults to access-controlled" available without inventing a runtime string map.

---

## 9. Fixture reconciliation

Fixtures are copied byte-for-byte from `research/fixtures/` to `tests/fixtures/`. The copies are
read-only evidence. `tests/fixtures/SHA256SUMS` records the hash of every copy; a test verifies the
copy against the hash and, when the research tree is present, against the original file. No fixture
is edited to make a test pass.

The WAF detector is intentionally narrow: exactly 1,462 bytes **and** contains `SlardarWAF`.
A real page containing the marker at another size is still a page; a shorter stub is not
auto-classified as a challenge. The fixture test pins both directions.

---

## 10. Phase 0 deviations and open questions

| Id | Deviation | Status |
|---|---|---|
| D1 | `store` and `media` do not depend on `core` yet | Intentional; the edge is added with the first domain id they use |
| D2 | `platform` has no `keyring` dependency | Keyring is Phase 8; Phase 0 only resolves paths |
| D3 | `spikes` are members but not default members | Keeps `openh264`/`eframe` out of the main build |
| D4 | No `auth-webview` feature flag exists | Adding it before Phase 8 would imply a build that cannot exist |
| D5 | Mock server lives in test code, not a shipped binary | Task 7 requires determinism; a test-only wiremock server is the smallest correct form |
| D6 | `rusqlite` is 0.41 (libsqlite3-sys 0.39.1), not the research's 0.32; MSRV is 1.89, not 1.85 | Security: `cargo deny` flags RUSTSEC-2026-0459 in bundled SQLite < 3.54.0; 0.39.1 bundles 3.54.1 and declares Rust 1.89 |
| D7 | No `rust-toolchain.toml` | `channel = "stable"` made rustup auto-install the MSVC toolchain on this GNU host; CI pins `stable` via `dtolnay/rust-toolchain@stable` instead |

Open question deferred to Phase 1: whether the binary should live in `crates/tiktok-rs` or a future
`apps/desktop` wrapper. Phase 0 keeps `crates/tiktok-rs` because the V2 layout and the workspace
default-members rule both point there; moving it later is a manifest change, not an architecture
change.

---

## 11. Sign-off checklist for Phase 0

- [x] Final crate list recorded (§6).
- [x] Auth/session inclusion decision recorded (§5) with ADR references.
- [x] Forbidden edges enumerated and mechanised (§7).
- [x] Capability default rule recorded (§8).
- [x] Fixture immutability rule recorded (§9).
- [x] Deviations recorded instead of silently resolved (§10).
- [ ] CI executed on a clean runner (pending; local commands recorded in
      `PHASE0_TEST_RESULTS.md`).

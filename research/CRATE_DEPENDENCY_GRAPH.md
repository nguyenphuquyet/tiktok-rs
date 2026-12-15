# Crate Dependency Graph

> **V1 — retained as input.** The client's actual structure is `RUST_CLIENT_ARCHITECTURE.md` (V2).
> The layering rules below remain a useful reference, but the crate names and the `api`-first shape
> do not apply. **§7 is the V2.1 addendum** and uses the real V2/V2.1 crate names (`web`, `session`,
> `auth`, `auth-webview`, `egui`-based `ui`).

**Status:** proposal. Versions are the ones current at 2026-12-14 on the research host's
`Cargo.lock`/registry; pin exact versions in the real workspace.

---

## 1. Internal graph

```
                    ┌──────────────────┐
                    │  tiktok-rs (bin) │
                    └───────┬──────────┘
             ┌──────────────┼───────────────┬──────────────┐
             ▼              ▼               ▼              ▼
        ┌────────┐     ┌────────┐      ┌─────────┐   ┌───────────┐
        │  app   │     │   ui   │      │telemetry│   │ platform  │
        └───┬────┘     └───┬────┘      └────┬────┘   └─────┬─────┘
            │              │                │              │
     ┌──────┼───────┐      │                │              │
     ▼      ▼       ▼      ▼                ▼              ▼
 ┌──────┐┌──────┐┌──────┐┌──────┐      (tracing)      (OS APIs)
 │ api  ││media ││store ││ core │
 └──┬───┘└──┬───┘└──┬───┘└──┬───┘
    │       │       │       │
    └───────┴───────┴───────┘
                ▼
             ┌──────┐
             │ core │   ← every layer depends on core; core depends on nothing internal
             └──────┘
```

**Edges (allowed):**

| From | To | Why |
|---|---|---|
| `tiktok-rs` | all | wiring only |
| `app` | `core`, `api`, `media`, `store`, `platform` | orchestration |
| `ui` | `core` | domain types + view-model traits only |
| `api` | `core`, `platform` | types + opener/keyring for auth |
| `media` | `core` | `PlaybackSource`, `VideoFrame` |
| `store` | `core` | types |
| `telemetry` | — (external only) | must not depend on domain |
| `platform` | — (external only) | OS-only, no domain knowledge |
| `core` | — | **no internal dependencies** |

**Forbidden (CI-enforced):**

| Forbidden edge | Why | Check |
|---|---|---|
| `core → api/media/store/ui` | would make the domain depend on I/O | `cargo tree -p core` must not list them |
| `ui → api/store/media` | UI must not perform I/O or own the engine | `cargo tree -p ui` |
| `api → store` | API must not persist; `app` decides | `cargo tree -p api` |
| `media → api` | engine must not fetch; transfer policy lives above it | `cargo tree -p media` |
| any → `tiktok-rs` | the binary is a leaf | cycle would fail anyway |
| `platform → core` | keeps OS glue reusable and testable | `cargo tree -p platform` |

These are asserted in CI with `cargo tree --edges normal --prefix none` greps, not just documented.
A merge that inverts an edge fails the build.

---

## 2. External dependencies per crate

### `core`

| Crate | Version | Licence | Purpose |
|---|---|---|---|
| `serde` | 1.0.x | MIT/Apache-2.0 | derive on domain types |
| `time` | 0.3.x | MIT/Apache-2.0 | `OffsetDateTime`, `Duration` |
| `thiserror` | 2.x | MIT/Apache-2.0 | error enums |
| `url` | 2.x | MIT/Apache-2.0 | `Url` in `resolve_link` |

No async, no I/O, no `tokio`. Deliberate: it keeps `core` compilable in a `no_std`-ish subset and
makes tests instant.

### `api`

| Crate | Version | Licence | Purpose |
|---|---|---|---|
| `reqwest` | 0.12 | MIT/Apache-2.0 | HTTP/2, pooling, redirects |
| `rustls` + `webpki-roots` | 0.23 / 0.26 | MIT/Apache-2.0 / MPL-2.0 | TLS without OpenSSL |
| `serde_json` | 1.0 | MIT/Apache-2.0 | wire types |
| `tokio` | 1.x (`net`, `time`, `sync`) | MIT | loopback listener, timers |
| `sha2`, `base64` | 0.10 / 0.22 | MIT/Apache-2.0 | PKCE |
| `rand` | 0.9 | MIT/Apache-2.0 | verifier, state |
| `secrecy` | 0.10 | MIT/Apache-2.0 | `SecretString` for tokens |
| `governor` (or a 60-line bucket) | 0.8 | MIT/Apache-2.0 | rate limiting |

`governor` is optional; a small token bucket is easier to reason about for 3 endpoints.

### `media`

| Crate | Version | Licence | Purpose |
|---|---|---|---|
| `libmpv2` / `mpv-client` (or hand-written FFI) | 0.3 / — | MIT | safe-ish bindings; fall back to `bindgen` + a thin wrapper |
| `raw-window-handle` | 0.6 | MIT/Apache-2.0 | surface handle |
| `wgpu` (via `ui`) | 30.x | MIT/Apache-2.0 | texture import; not a direct dep if `ui` owns the device |
| `parking_lot` | 0.12 | MIT/Apache-2.0 | the triple-ring mutex |
| `crossbeam-channel` | 0.5 | MIT/Apache-2.0 | render↔app messaging without async |

**Licence note `[F]`:** `libmpv` itself is not a crates.io dependency; it is a native library.
The binding's licence is irrelevant to mpv's. The **build** must be `--enable-lgpl`, recorded in
`third_party/libmpv/BUILD.md` with a hash, and its source offered to recipients.

### `store`

| Crate | Version | Licence | Purpose |
|---|---|---|---|
| `rusqlite` (`bundled`) | 0.32 | MIT | SQLite, no system dep |
| `r2d2` + `r2d2_sqlite` | 0.8 / 0.25 | MIT/Apache-2.0 | small read pool (optional; one connection may suffice) |
| `blake3` | 1.x | CC0/Apache-2.0 | asset URL/object hashing |
| `tokio` (`sync`) | 1.x | MIT | the single-writer mailbox |

### `ui`

| Crate | Version | Licence | Purpose |
|---|---|---|---|
| `slint` | 1.x | GPLv3 **or** royalty-free/commercial | declarative UI |
| `winit` | 0.30 | MIT/Apache-2.0 | window/event loop |
| `wgpu` | 30.x | MIT/Apache-2.0 | GPU device, texture upload, present |
| `image` | 0.25 | MIT/Apache-2.0 | cover decode (jpeg/png/webp) |

`[F]` Slint's licence tiers as of 2026-12-14 (`https://slint.dev/pricing`): GPLv3 (source
disclosure), free "Individual" royalty-free tier for proprietary desktop/mobile/web with 100
devices/year, paid tiers for organisations. `deny.toml` must state which tier this project relies
on; that is a business decision, not a technical one.

### `platform`

| Crate | Version | Licence | Purpose |
|---|---|---|---|
| `keyring` | 3.x | MIT/Apache-2.0 | OS credential store |
| `open` | 5.x | MIT | system browser |
| `directories` | 6.x | MIT/Apache-2.0 | app-data paths |
| `windows` (target-gated) | 0.62 | MIT/Apache-2.0 | execution state, single-instance mutex |
| `objc2-*` (target-gated) | 0.3 | MIT | macOS specifics |

### `telemetry`

| Crate | Version | Licence | Purpose |
|---|---|---|---|
| `tracing` / `tracing-subscriber` / `tracing-appender` | 0.1 / 0.3 / 0.2 | MIT | structured logs |
| `secrecy` | 0.10 | MIT/Apache-2.0 | redaction at the type level |

### `tiktok-rs` (binary)

| Crate | Version | Licence | Purpose |
|---|---|---|---|
| `clap` | 4.x | MIT/Apache-2.0 | CLI (`--safe-mode`, `--reset-cache`, `--version`) |
| `anyhow` | 1.x | MIT/Apache-2.0 | top-level error reporting |
| `single-instance` or a named mutex | — | MIT | one window |

---

## 3. Estimated graph size

`[A]` (M) Rough transitive counts, based on comparable workspaces:

| Crate | direct | transitive (unique) |
|---|---|---|
| `core` | 4 | ~15 |
| `api` | 9 | ~120 |
| `media` | 5 | ~80 |
| `store` | 4 | ~25 |
| `ui` | 4 | ~180 (wgpu + Slint) |
| `platform` | 4 | ~60 |
| **workspace total (unique)** | — | **~260** |

For comparison, ytm-rs's single crate pulls in eframe/wgpu/rodio/openh264/windows and is of the
same order. The workspace does not increase the dependency count; it makes the graph inspectable.

---

## 4. Build profiles and features

```toml
[workspace]
resolver = "3"
members = ["crates/*"]

[workspace.package]
edition = "2024"
rust-version = "1.88"
license = "TBD"          # business decision; see LEGAL_AND_COMPLIANCE §6

[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
time  = { version = "0.3", features = ["serde", "formatting"] }
# ... shared pins, no duplication across crates

[profile.release]
lto = "thin"
codegen-units = 1
panic = "abort"          # no unwinding across FFI
strip = "symbols"
```

`panic = "abort"` is required with C FFI: unwinding across `extern "C"` is UB. Any panic inside
an mpv callback must be caught and turned into a state transition *before* it reaches the FFI
boundary.

---

## 5. CI checks on the graph

1. `cargo tree -p core --edges normal` contains no internal crate.
2. `cargo tree -p ui` contains no `reqwest`, `rusqlite`, or `libmpv`-binding crate.
3. `cargo deny check licenses` against `deny.toml` (allow-list: MIT, Apache-2.0, BSD-3-Clause,
   ISC, MPL-2.0, Unicode-3.0, Zlib, LGPL-2.1 with the libmpv exception, and the chosen Slint
   tier). GPL-2.0/3.0 explicitly denied.
4. `cargo deny check bans` — no duplicate `openssl`, no `native-tls` in the default feature set.
5. `cargo audit` on every PR.
6. `cargo udeps` to catch a crate that stops being used (workspace drift).

---

## 6. Conclusion

The graph is a layered DAG with `core` at the bottom and a single binary at the top. Its value is
not the drawing; it is that the forbidden edges are **testable**, which is the concrete fix for
the ytm-rs finding that a single crate with ~50 modules has no enforced layering
(`YTM_RS_ARCHITECTURE_AUDIT.md` A1).

---

## 7. V2.1 addendum — authentication and session crates

Added 2026-12-14 for Section 7. This section supersedes the V1 `api`-shaped auth sketch above: the
V2.1 workspace has **no `api` crate** and no OAuth token broker in the default graph. The
authoritative descriptions are `RUST_CLIENT_ARCHITECTURE.md` §3/§19 and
`RUST_AUTH_IMPLEMENTATION.md` §1.

### 7.1 New crates and their edges

| Crate | Depends on | Why |
|---|---|---|
| `session` | `core`, `platform` | snapshot types, cookie policy, keyring store, registry, jars |
| `auth` | `core`, `session` | login state machine, `LoginSurface`/`SessionProbe` traits |
| `auth-webview` | `auth`, `session`, `platform` (+ `wry`, `tao`) | the only crate with a browser engine |

Incoming edges: `app → {auth, session}`, `web → session` (`SessionHandle` only),
`ui → session` (types only), `tiktok-rs → auth-webview` (feature-gated).

```toml
# workspace members (V2.1)
members = [
  "crates/core", "crates/app", "crates/web", "crates/parser", "crates/media",
  "crates/store", "crates/session", "crates/auth", "crates/ui", "crates/platform",
  "crates/telemetry", "crates/tiktok-rs",
]
# optional member, compiled only when the feature is on
#   crates/auth-webview
```

`auth-webview` is an **optional** member declared under the binary's feature:

```toml
[features]
default = []
auth-webview = ["dep:auth-webview"]
```

so `cargo build` (default) never resolves `wry`/`tao`, and CI can assert it.

### 7.2 External dependencies added

| Crate | Version | Licence | Used by | Purpose |
|---|---|---|---|---|
| `wry` | 0.5x | MIT/Apache-2.0 | `auth-webview` | WebView abstraction (`WebContext`, `cookies()`, handlers) |
| `tao` | 0.3x | MIT/Apache-2.0 | `auth-webview` | the child process's window/event loop |
| `keyring` | 3.x | MIT/Apache-2.0 | `platform` | already present; now load-bearing for `session` |
| `secrecy` | 0.10 | MIT/Apache-2.0 | `session` | `SecretString` for cookie values |
| `zeroize` | 1.x | MIT/Apache-2.0 | `session` | drop-time clearing |
| `sha2` | 0.10 | MIT/Apache-2.0 | `session` | snapshot integrity |
| `uuid` | 1.x | MIT/Apache-2.0 | `core`/`session` | locally generated `AccountId` |
| `base64` | 0.22 | MIT/Apache-2.0 | `session` | chunk encoding |

`[F]` `wry` and `tao` are MIT/Apache-2.0 and pass `cargo deny`; the WebView **runtime** (WebView2,
WKWebView, WebKitGTK) is not a crate and is patched by the OS/vendor, which is recorded as an
accepted supply-chain exposure (`AUTHENTICATION_SECURITY_REVIEW.md` A25/A26).

### 7.3 Forbidden edges (V2.1)

| Edge | Why forbidden | CI check |
|---|---|---|
| `core → session/auth/web` | domain stays I/O-free and secret-free | `cargo tree -p core` |
| `session → auth` | the store must not depend on the login flow | `cargo tree -p session` |
| `ui → auth-webview` / `ui → platform` | UI never spawns a browser or a process | `cargo tree -p ui` |
| `web → auth` | transport must never start a login | `cargo tree -p web` |
| any crate except `auth-webview` → `wry`/`tao` | keeps the default build engine-free | grep + `cargo tree --no-default-features` |
| `session → store` (SQLite) | secrets never reach the database | `cargo tree -p session` |

`web → session` is **allowed** and is the only way a request obtains cookies: `web` consumes a
`SessionHandle` built by `app`; it cannot construct one from strings, and it has no cookie-injection
API (§5 of `SECURITY_RESEARCH.md`).

### 7.4 CI assertions added to §5

7. `cargo tree -p tiktok-rs --no-default-features` lists neither `wry` nor `tao`.
8. `cargo tree -p tiktok-rs --features auth-webview` lists `wry`/`tao` **only** beneath
   `auth-webview`.
9. `cargo tree -p session` lists no `rusqlite` and no `auth`.
10. `rg -i "wry|tao|webview|webkit|webview2" crates/ --glob '!crates/auth-webview/**'` is empty.
11. `cargo deny check licenses` covers the eight crates in §7.2; no new GPL edge appears.
12. A `session` test asserts every attestation deny-list name is rejected (§7.5).

### 7.5 The one dependency the graph must *not* grow

There is still **no signing crate, no token-broker client, and no attestation module** in the graph.
The deny-list in `session` is a data constant plus a pure policy function; it is not a
reimplementation of anything. `ADR-0011`'s rule applies unchanged: if a future dependency would
let the client produce `X-Bogus`/`X-Gnarly`/`msToken` or solve a challenge, the graph check in §7.4
is the mechanism that fails the build before review.

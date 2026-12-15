# Technology Selection

> **V2 notice.** The UI and media selections below are V1 and are superseded by
> `ADR_0002_YTM_RS_UI_REUSE.md` (egui for v1) and `ADR-0013-media-backend-strategy.md`
> (`openh264` first, libmpv optional). The rest of the analysis remains useful input. See
> `README.md`.

**Observed:** 2026-12-14. Every choice below is justified against a requirement, and every
rejected alternative names the reason. Choices that are provisional say so.

Legend: **A** = adopted, **P** = provisional (needs a spike), **R** = rejected.

---

## 1. Summary

| Concern | Choice | Status | ADR |
|---|---|---|---|
| Language | Rust, edition 2024, MSRV pinned | A | — |
| UI | **Slint** (declarative) for chrome; native texture for video | P | ADR-0001 |
| Windowing/GPU | `winit` + `wgpu` | P | ADR-0001 |
| Async runtime | `tokio` (multi-thread) | A | ADR-0002 |
| HTTP | `reqwest` with `rustls` | A | ADR-0003 |
| JSON | `serde` + `serde_json` | A | — |
| Time | `time` (not `chrono`) | A | — |
| Database | SQLite via `rusqlite` (bundled) + `refinery`-style migrations | A | ADR-0006 |
| Cache | SQLite for records; files for documents/assets | A | ADR-0007 |
| Media engine | libmpv, LGPL build | P | ADR-0005 |
| Audio output | mpv's AO (WASAPI/CoreAudio/PipeWire) | P | ADR-0005 |
| Secrets | `keyring` | A | ADR-0004 |
| Logging | `tracing` + `tracing-subscriber` | A | — |
| Errors | `thiserror` in libs, `anyhow` at boundaries | A | — |
| Tests | unit + `insta` snapshots + `proptest` for parsers | A | — |
| Build | Cargo workspace, `cargo-dist`/platform CI | A | ADR-0008 |
| Platform glue | own `platform` crate, no vendored forks | A | ADR-0009 |
| API strategy | official API only | A | ADR-0010 |

---

## 2. Language and toolchain

**Rust, edition 2024. `[A]`**

* Why: memory safety for a network-facing media app, a single binary, C interop for libmpv, and
  the reference project is Rust so patterns are comparable.
* Rejected: C++ (memory-safety cost, no benefit here), TypeScript/Electron (the brief forbids a
  web-engine playback workaround, and a 100 MB runtime for a video shell is poor), Go (GC pauses
  in a 60 fps path, weaker C interop).
* Toolchain pin: `rust-toolchain.toml` with an exact channel. The research host had to fall back
  to a GNU target because no MSVC linker was installed; the production build must standardise on
  MSVC on Windows (`[F]` environment constraint), and CI must build all three targets.
* MSRV: keep one minor behind stable to avoid ecosystem churn. `[A]` (M)

## 3. UI framework — `P` (ADR-0001)

Candidates and the decisive facts:

| Framework | Model | Video texture | Strengths | Weaknesses |
|---|---|---|---|---|
| **Slint** | declarative, own compiler | custom `Image`/texture item; native GL/D3D renderer | real widget set, accessibility, designer tooling, small runtime | young ecosystem; licence tiers; custom texture integration must be proven |
| egui | immediate mode | trivial (`TextureHandle`) | fastest to build, proven in ytm-rs | no native scrolling/gestures, dense-app feel, weak a11y |
| iced | retained, Elm-style | `image` widget, shader widget | pure Rust, good architecture | smaller ecosystem, custom video surface still awkward |
| Qt (cxx) | C++ widgets | `QVideoSink`/native | mature, accessible | C++/build complexity, LGPL/commercial terms, huge |
| Tauri/WebView | HTML/CSS | `<video>` | fastest UI iteration | **brief forbids web playback**, and a web UI is a web app |

`[F]` Slint licensing observed 2026-12-14 (`https://slint.dev/pricing`): GPLv3 (source
disclosure), a free "Individual" royalty-free tier for proprietary desktop/mobile/web use with
100 devices/year and no royalties, and paid tiers for organisations by size. There is no longer a
per-device royalty on desktop. A distributed proprietary app by an individual is within the free
tier; an organisation must buy or use GPLv3.

**Why Slint is provisional:** the only thing that matters is whether a video texture can be
composited at 60 fps with correct colour and no copy, on all three platforms. That must be a
one-week spike before the ADR is accepted. If it fails, the fallback is **egui + a custom
`egui_wgpu` paint callback**, which is proven to work but weaker as a *product* UI.

## 4. Async runtime — `A` (ADR-0002)

**tokio**, multi-thread, one runtime owned by the core. `[F]` ytm-rs uses the same (`Cargo.toml:41`)
and the pattern is sound: UI thread is not async; all I/O is.

* Rejected: `async-std` (maintenance mode), `smol` (smaller ecosystem, no benefit here),
  no-async with threads (worse cancellation and timeouts for HTTP).
* Rule: the runtime never owns the render thread. mpv's render thread is a dedicated OS thread,
  not a tokio worker (`render.h` threading contract).

## 5. HTTP — `A` (ADR-0003)

**`reqwest` + `rustls` + `gzip` + `json`.**

* Why: async, HTTP/2, connection pooling, redirect policy, timeouts, and a TLS stack that does
  not require OpenSSL on Windows.
* Rejected: `hyper` directly (too low-level, we would rebuild pooling), `ureq` (blocking),
  native-tls (platform TLS differences; fine as a fallback feature).
* Hard requirements: per-endpoint token bucket, `Retry-After` handling, a single `User-Agent`
  that identifies the app and version, and **no** attempt to mimic a browser UA. `[F]` UA spoofing
  did not pass TikTok's WAF anyway (`TIKTOK_WEB_ARCHITECTURE.md` §2).

## 6. Data and time

**`serde`/`serde_json`** `[A]` — required by `reqwest`'s `json` feature and universal.

**`time` instead of `chrono`** `[A]` — `time` is smaller, has explicit `OffsetDateTime`, and
avoids `chrono`'s `Local` footguns. Store every timestamp as an integer (`i64` seconds or ms) in
SQLite and convert at the edge; never store a formatted string.

Rule `[F]`: `create_time` is seconds, `cursor` is milliseconds. Two types, not one:
`UnixSeconds(i64)` and `UnixMillis(i64)`, so a mix-up is a compile error.

## 7. Database — `A` (ADR-0006)

**`rusqlite` with `bundled`** so there is no system-SQLite dependency, WAL enabled, migrations as
numbered SQL files applied in a transaction with `user_version`.

* Why: p02 measured 25× faster cold start and 7× faster per-author queries than JSON at 50k
  records.
* Rejected: `sqlx` (async but compile-time query checking requires a DB at build time; heavier),
  `sled`/`redb` (no SQL, no ad-hoc inspection, less mature tooling), JSON files (p02).
* Access rule: **one writer task**, a small read pool. SQLite's WAL allows concurrent readers but
  a single process should still serialize writes to avoid `SQLITE_BUSY` churn.

## 8. Media — `P` (ADR-0005)

**libmpv built with `--enable-lgpl`, render API (D3D11 on Windows, GL elsewhere), `gpu-next`.**
See `MEDIA_ENGINE_COMPARISON.md` for the full matrix. Provisional until a spike validates interop
on the three platforms.

## 9. Secrets, logging, errors

* **`keyring`** `[A]` — OS credential stores; tokens only, never in the DB.
* **`tracing`** `[A]` — structured spans for "load item", "refresh token", "seek"; a rolling file
  sink that is size-capped and redacts secrets by type.
* **`thiserror`** for library error enums, **`anyhow`** only in the binary's top level. `[A]`
* **No `unwrap` in library crates.** Clippy `unwrap_used`/`expect_used` denied outside tests.

## 10. Testing and CI

* Unit tests in-module (`#[cfg(test)] mod tests`), mirroring ytm-rs's discipline (1,254 tests).
* `insta` snapshots for JSON fixtures (Video Object, envelope, error bodies) — schema drift
  shows up as a diff.
* `proptest` for the query-string parser, cursor arithmetic, and the transfer policy.
* One integration test per real API contract, gated behind a `live-api` feature and a token from
  the environment; never run in CI by default.
* CI matrix: Windows MSVC, macOS aarch64, Linux x86_64; `cargo deny` for licences (`[F]` the
  libmpv LGPL build and the Slint tier must be allow-listed explicitly), `cargo audit`, clippy
  `-D warnings`.

## 11. Packaging and distribution

* `cargo-dist` or platform-native installers (MSIX/NSIS, `.dmg`, AppImage/deb). `[A]`
* libmpv is shipped as a dynamic library with its licence text and a written offer of source;
  the exact build flags are recorded in `third_party/` with a hash. `[F]` LGPL obligation.
* Auto-update: signed manifests; no silent code execution from a URL.
* Desktop has **no** store requirement in TikTok's app review guidelines (`[F]` by absence), but
  Windows SmartScreen signing is still required for a non-scary install.

## 12. Explicitly rejected technologies

| Technology | Why rejected |
|---|---|
| Electron / Tauri webview / CEF for playback | brief forbids a web-engine playback workaround; also opaque to overlays and offline |
| WebView cookie harvesting (ytm-rs style) | ToS III.3(a)/(m)/(p); WAF defeats it |
| Request-signature reimplementation (`X-Bogus` etc.) | same, plus unbounded maintenance |
| Bundled software H.264 for primary playback | p03 + resolution/fps budget; OpenH264 binary licensing |
| GPL builds of mpv/FFmpeg/GStreamer `ugly` | incompatible with a proprietary binary |
| ytm-rs source reuse | GPL-3.0-only (`Cargo.toml:5`) |
| `chrono` | unnecessary surface; `time` is sufficient |
| `sqlx` | build-time DB requirement outweighs async ergonomics here |

---

## 13. What would change these decisions

1. A Slint spike failing at 60 fps → egui + `egui_wgpu` callback (ADR-0001 amended).
2. libmpv D3D11 interop failing on target GPUs → platform decode + own renderer, or GStreamer.
3. TikTok approving a native playback programme → the media source layer becomes real, and the
   engine decision becomes performance-critical rather than forward-looking.
4. The project deciding to be GPL-3.0 → ytm-rs reuse and mpv GPL builds become legal, which
   would remove two constraints at once (not recommended; it changes the product).

<div align="center">
  <img src="assets/icon/icon.png" alt="tiktok-rs app icon" width="112">
  <h1>tiktok-rs</h1>
  <p><strong>TikTok Web in a fast, native desktop app.</strong></p>
  <p>Built in Rust with egui, OpenH264 and a hand-written ISO-BMFF pipeline. No WebView, no Electron, no request signing, and no browser player underneath.</p>

  <p>
    <a href="https://github.com/nguyenphuquyet/tiktok-rs/releases/latest"><img src="https://img.shields.io/github/v/release/nguyenphuquyet/tiktok-rs?style=flat-square&color=fe2c55" alt="Latest release"></a>
    <a href="https://github.com/nguyenphuquyet/tiktok-rs/releases"><img src="https://img.shields.io/github/downloads/nguyenphuquyet/tiktok-rs/total?style=flat-square&color=fe2c55" alt="Downloads"></a>
    <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-333?style=flat-square" alt="Platforms">
    <img src="https://img.shields.io/badge/phase-5-fe2c55?style=flat-square" alt="Phase 5">
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-UNLICENSED-333?style=flat-square" alt="License: UNLICENSED"></a>
  </p>

  <p>
    <a href="#features">Features</a> ·
    <a href="#screenshots">Screenshots</a> ·
    <a href="#usage">Usage</a> ·
    <a href="#building-from-source">Build from source</a> ·
    <a href="#architecture">Architecture</a> ·
    <a href="#safety-boundary">Safety boundary</a>
  </p>
</div>

<p align="center">
  <img src="docs/readme/hero.png" alt="tiktok-rs playing a For You clip in the theater stage, with the feed, transport controls and playback-source badge" width="100%">
</p>

## Why tiktok-rs

Most TikTok desktop apps are the website inside a hidden browser, with all of the page weight, the session material and the request signing that come with it. tiktok-rs draws its own interface and decodes its own media, so the app is a native Rust program from the first frame to the last audio sample.

| | tiktok-rs | TikTok in a browser | WebView wrappers |
| --- | --- | --- | --- |
| Interface | native egui widgets | website | website in a WebView |
| Runs a browser or Electron | **no** | yes | yes |
| Request signing / `msToken` | **not implemented** | in-page JavaScript | in-page JavaScript |
| Video and audio | native H.264 + AAC-LC | browser codecs | browser codecs |
| Media cache | bounded LRU on disk | browser cache | browser cache |
| Sign-in | **not supported** | yes | yes |

The trade-off is deliberate: tiktok-rs only reads what the public, anonymous web endpoints return. When the edge answers with a WAF challenge, a rate limit or an expired URL, it falls back to the saved fixture, the local clip or the poster instead of trying to get around the barrier.

## Table of contents

- [Why tiktok-rs](#why-tiktok-rs)
- [Features](#features)
- [Screenshots](#screenshots)
- [Installation](#installation)
- [Usage](#usage)
- [Building from source](#building-from-source)
- [Architecture](#architecture)
- [Safety boundary](#safety-boundary)
- [Testing](#testing)
- [Notes](#notes)
- [Contributing](#contributing)
- [License](#license)
- [Acknowledgements](#acknowledgements)

## Features

**Feed and reads**
- **For You:** the anonymous For You feed, rendered as a vertical pager of cards with covers, authors, captions, sounds and metrics. Keyboard and wheel navigation, with list and grid fallbacks.
- **Comments, profile and search:** a comment drawer, the `@tiktok` profile header and suggestion lists, all read through the same identity-free client.
- **Fixture fallback:** every read surface degrades to the saved fixtures when the live answer is a challenge, a rate limit or a network failure, and Settings shows the redacted reason.
- **Covers:** JPEG/PNG/WebP covers are decoded in-process and cached, so scrolling does not re-download what is already on screen.

**Playback**
- **Native video:** a range-capped GET feeds a hand-written ISO-BMFF demuxer; H.264 is decoded with OpenH264 and converted to RGBA with the stream's own VUI colour metadata.
- **Native audio:** AAC-LC is decoded in-process and routed to the default output device, with a real-time null sink when no device exists. The audio clock is the master clock for video presentation.
- **Transport:** play/pause, seek, speed, volume, mute, loop and auto-advance, with a progress bar, timestamps and a frame queue that drops instead of growing.

**Streaming and the media cache**
- **Bounded streaming:** the active clip streams through the allow-listed CDN client with a `Range`-resumable GET capped at 64 MiB. A `200` during a resume replaces the buffer; a `206` is trusted only when its `Content-Range` start matches.
- **Least-recently-used disk cache:** clips are written atomically (`.part` + rename) to a 384 MiB cache, keyed by a SHA-256 of item id, host and path, and evicted by `last_used_at`. The budget is configurable from 16 to 4096 MiB.
- **One item ahead:** the next item's cover and media are prefetched once (N+1 only). Scrolling or skipping cancels the in-flight job cooperatively, so a fast swipe never builds a queue of fetches.
- **Honest fallback:** an expired URL (`403`), a challenge or a malformed container falls back to the cached clip, then the local clip, then the poster. A badge on the stage says **streaming**, **cached** or **local**, so the UI never pretends a clip is live when it is not.
- **Offline replay:** `--offline` opens no socket, but a clip cached during an earlier session still plays.
- **Cache management:** Settings › Data and platform shows entries, bytes and the budget, and clears the cache in one click.

**Desktop and reach**
- **Themes and language:** light and dark, glass panels with a solid fallback, reduced motion, and a Vietnamese/English interface.
- **Headless benches:** `--media-bench`, `--memory-bench`, `--bench` and `--live-probe` run without a display or GPU, so the numbers in the reports are reproducible.
- **Release packaging:** optimized Windows, Linux and macOS builds from one workflow, shipping only the binary, `README.md` and `LICENSE`.

## Screenshots

<p align="center">
  <img src="docs/readme/playing-light.png" alt="tiktok-rs in light mode with a clip playing in the theater stage" width="100%">
</p>

<p align="center">
  <img src="docs/readme/settings.png" alt="tiktok-rs Settings showing the anonymous session boundary and the data and platform section" width="49%">
  <img src="docs/readme/foryou-dark.png" alt="tiktok-rs For You feed list in dark mode" width="49%">
</p>

## Installation

There is no packaged installer yet. Release builds are produced by
[`.github/workflows/release.yml`](.github/workflows/release.yml) on a `v*` tag
(or a manual dispatch) for Windows x86_64 (MSVC), Linux x86_64 and macOS
aarch64, and are attached to the [latest release](https://github.com/nguyenphuquyet/tiktok-rs/releases/latest)
as a tarball containing the binary, `README.md` and `LICENSE`.

Until a release is published, [build from source](#building-from-source).

## Usage

Running the binary with no arguments opens the desktop window and tries the
public anonymous reads first.

```sh
# Desktop app (default). Live reads with fixture fallback, streaming media.
cargo run -p tiktok-rs --features window

# Never open a socket. A clip cached earlier can still replay.
cargo run -p tiktok-rs --features window -- --offline

# Force a local clip, with a paused first frame at 1.5 s.
cargo run -p tiktok-rs --features window -- \
  --offline --media tests/fixtures/media/testh264_3s.mp4 --paused --seek 1.5

# A smaller media cache: 16..=4096 MiB, default 384.
cargo run -p tiktok-rs --features window -- --cache-budget-mib 256
```

| Flag | Meaning |
| --- | --- |
| `--offline` | Read the saved fixtures and open no socket. |
| `--fixture <path>` | Read the For You page from a fixture file. |
| `--media <path>` / `--no-media` | Force a local MP4, or disable video entirely. |
| `--seek <s>`, `--paused` | Start position and paused preview. |
| `--audio <auto\|silent\|off>` | Output device, real-time null sink, or wall clock. |
| `--cache-budget-mib <n>` | On-disk media-cache budget in MiB. |
| `--screenshot <out.png>` | Render the shell and write a PNG, then exit. |
| `--live-probe [--json]` | Bounded live check of every read surface and media. |
| `--media-bench`, `--memory-bench`, `--bench` | Headless playback, feed-memory and render measurements. |
| `--caps` | Print the compiled capability table. |

`--live-probe` reports only a state, an origin, a byte count and a latency per
surface. It never prints a URL, a host or a query.

## Building from source

You need Rust 1.89 or newer (edition 2024) and a C toolchain for the bundled
OpenH264 sources.

**Linux** also needs the window and audio development packages:

```sh
sudo apt-get install -y libasound2-dev libgl1-mesa-dev libwayland-dev \
  libx11-dev libx11-xcb-dev libxcb-render0-dev libxcb-shape0-dev \
  libxcb-xfixes0-dev libxcursor-dev libxi-dev libxkbcommon-dev libxrandr-dev \
  pkg-config
```

**Windows** builds with the MSVC toolchain; **macOS** needs Xcode command line
tools. Then:

```sh
git clone https://github.com/nguyenphuquyet/tiktok-rs.git
cd tiktok-rs

# Debug window build.
cargo run -p tiktok-rs --features window

# Release build. Set these two to skip the multi-minute LTO/link step locally.
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo build --release --features window -p tiktok-rs
```

CI builds and tests with `--no-default-features`, so no display or GPU is
required to verify the workspace:

```sh
cargo fmt --all -- --check
cargo test --no-default-features
cargo clippy --all-targets --no-default-features -- -D warnings
cargo deny check
cargo audit
sh scripts/check-boundaries.sh
sh scripts/check-deps.sh
sh scripts/check-no-bypass.sh
```

## Architecture

The workspace is split so that each boundary is a compile-time dependency.

| Crate | Responsibility |
| --- | --- |
| `tiktok-core` | Capability model, barriers and policy errors. No I/O. |
| `tiktok-parser` | Pure HTML/island parsing. No network, no clock. |
| `tiktok-web` | Transport, WAF classification, host allow-list, media GET. |
| `tiktok-store` | SQLite persistence: assets, identities, bounded media-cache index. |
| `tiktok-media` | ISO-BMFF demux, OpenH264 decode, VUI colour conversion, playback engine. |
| `tiktok-ui` | Native egui shell: theater stage, feed, drawers, controls. |
| `tiktok-app` | Services: anonymous client, feed, covers, comments, profile, media + cache. |
| `tiktok-platform` | OS glue: app paths, instance lock. |
| `tiktok-telemetry` | Tracing and redaction. |
| `tiktok-rs` | Binary: desktop shell, CLI, headless benches. |

The design relies on a few hard rules: `tiktok-core` has no I/O and no async;
`tiktok-ui` never depends on `tiktok-web`, `tiktok-store` or `tiktok-media`;
`tiktok-media` never opens a socket; `tiktok-parser` never reads a clock.

## Safety boundary

This project is a research-grade client for the public, anonymous side of
TikTok Web. It deliberately does **not** implement:

- request signing (`X-Bogus`, `msToken`, `X-Gnarly`) or signature replay,
- CAPTCHA interaction or WAF solving,
- a WebView, `wry`, or any embedded browser session,
- credential collection, cookie capture or a sign-in session crate,
- retries against a challenge, a rate limit or an expired URL.

The only identity material stored is the anonymous `ttwid` cookie the public
endpoints already return, kept in the local SQLite database. Media, covers and
comments are cached locally; nothing is sent anywhere except the requests the
UI itself makes. There is no telemetry.

TikTok and ByteDance are trademarks of their respective owners. tiktok-rs is
not affiliated with, endorsed by or supported by them.

## Testing

The workspace ships fixtures and deterministic tests, so the default test run
never touches the network:

- `tiktok-store`: round-trip, LRU eviction order, touch-on-read, clear with
  orphan cleanup, truncated files, invalid keys and oversized writes.
- `tiktok-web`: Range resume, `Content-Range` validation, cancellation, byte
  caps and host allow-listing, exercised with `wiremock`.
- `tiktok-app`: cache hit without a socket, stream → cache → single-request
  reuse, `403`, malformed containers, cancellation and the size cap.
- `tiktok-ui`: source badge, cache panel and the existing shell interaction
  tests, driven through headless `egui` frames.

`cargo test` prints the live counts. The implementation reports and research
package stay on the development machine and are not part of this repository.

## Notes

- Phase 5 here is streaming media, not the roadmap's comments/search/profile
  phase. That work shipped in Phase 2; the reordering is documented in the
  local `implementation/PHASE5_REPORT.md`.
- Media lives under the platform cache directory (`%LOCALAPPDATA%\tiktok-rs\cache\media`
  on Windows, `$XDG_CACHE_HOME/tiktok-rs/media` on Linux,
  `~/Library/Caches/tiktok-rs/media` on macOS).
- The audio path uses a real-time null sink when no device exists, so headless
  benches measure the same clock the windowed app uses.

## Contributing

Issues and pull requests are welcome. Before opening one, run the gates from
[Testing](#testing) and keep the boundary rules intact. Changes that add
signing, CAPTCHA handling, a WebView or credential storage are out of scope by
design.

## License

`UNLICENSED`, all rights reserved. No license is granted for redistribution or
derivative works until the legal review recorded in the research package
concludes. Do not redistribute fixtures, captures or research material.

Bundled third-party components keep their own licenses: egui and eframe
(MIT/Apache-2.0), OpenH264 (BSD-2-Clause, Cisco), Inter (OFL-1.1), Lucide
(ISC) and SQLite (public domain). `cargo deny` checks the dependency graph.

## Acknowledgements

- [ytm-rs](https://github.com/grapedjuice/ytm-rs) for showing what a native
  Rust desktop music client can feel like; this README's layout follows it.
- [egui](https://github.com/emilk/egui) and [eframe](https://github.com/emilk/egui/tree/master/crates/eframe).
- [openh264-rs](https://github.com/ralfbiedert/openh264-rs) and Cisco's OpenH264.
- SQLite, rusqlite and the Rust cryptography and HTTP ecosystem.

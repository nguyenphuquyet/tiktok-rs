# Research prototypes (p01–p06)

**Status:** research only. Nothing in this directory is product code, nothing here may be
imported by the future application workspace, and every crate here is expected to be thrown
away once its question is answered.

**Measured:** p01–p04. **Designed, not executed:** p05–p06 (auth handoff and multi-account keyring);
they require `ADR-0015`/`ADR-0016` acceptance and are recorded here so the design is reviewable
before code exists.

**Observation date for every measurement in this directory: 2026-12-14.**
**Host:** Windows, 4 logical cores, NVIDIA GeForce GT 420, no MSVC linker, no GStreamer, no mpv.
**Toolchain:** `stable-x86_64-pc-windows-gnu`, `--release` (opt-level 3, thin LTO, 1 CGU).

## Why these four

The research questions that could be answered *without* TikTok credentials, without a
production auth client, and without violating any access control were narrowed to four
measurements that actually change a design decision:

| # | Prototype | Question it answers | Decision it informs |
|---|-----------|---------------------|---------------------|
| p01 | `p01_oauth_loopback` | Can a plain Rust process own the OAuth redirect with a loopback listener, and do the two PKCE encodings (RFC 7636 base64url vs TikTok's hex) actually differ? | ADR-0004 (auth strategy), `AUTHENTICATION_ARCHITECTURE.md` |
| p02 | `p02_cache_bench` | At 50k video records, is a SQLite/WAL store worth adding over a JSON document? | ADR-0006 (database), ADR-0007 (cache strategy) |
| p03 | `p03_frame_path` | What does the CPU half of a decoder→texture path cost at 9:16 resolutions, and does row-parallel banding buy enough to matter? | ADR-0005 (media engine), `NATIVE_VIDEO_RENDERING.md` |
| p04 | `p04_range_prefetch` | On a high-RTT link, does "64 KiB first block + N parallel range workers" beat one sequential request, and by how much? | `MEDIA_PIPELINE_ARCHITECTURE.md` |
| p05 | `p05_webview_cookie_handoff` | Can a child-process WebView read HttpOnly cookies from a local page, filter by policy, hand off without leaking, and delete the profile? | `ADR-0015`, `LOGIN_FLOW_ARCHITECTURE.md` |
| p06 | `p06_multi_account_keyring` | Can two account snapshots be chunked, bound, replaced, deleted, and proven non-bleeding in the OS keyring? | `ADR-0016`, `SESSION_MANAGEMENT_DESIGN.md` |

## Measured results (summary)

| Metric | Value | Source |
|--------|-------|--------|
| Loopback OAuth handshake, accept→validate→reply | **0.75 ms** (client RTT 0.66 ms) | p01, single run |
| PKCE challenge length | base64url **43 chars** vs TikTok-doc hex **64 chars** (same 32-byte digest) | p01 |
| Ephemeral loopback ports, 20 binds | **20/20 distinct**, all on `127.0.0.1` | p01 |
| Cache store size, 50k records | SQLite **32.21 MiB** vs JSON **34.01 MiB** | p02 |
| Bulk write, 50k records | SQLite **1.81 s** vs JSON **189 ms** | p02 |
| Cold start → first page | SQLite **6.67 ms** vs JSON **168 ms** | p02 |
| Page query (20 rows, median) | SQLite **89.6 µs** vs JSON **0.1 µs** (in-memory binary search) | p02 |
| Per-author query (median) | SQLite **96.8 µs** vs JSON **691 µs** (linear scan) | p02 |
| YUV420→RGBA 1080×1920, scalar | **16.39 ms** (61 fps ceiling) | p03 |
| YUV420→RGBA 1080×1920, 4-thread banded | **4.18 ms** (239 fps ceiling) | p03 |
| Frame handoff (triple buffer, 10k frames) | **< 1 ns/frame** (timer resolution) | p03 |
| Time to first 64 KiB, 120 ms RTT / 1.5 MiB/s | sequential whole file **4.58 s**, 64 KiB read **125 ms**, block reader **171 ms** | p04 |
| Time to complete 6 MiB, same link | sequential **4.58 s** vs block reader **2.00 s** | p04 |

Full method, raw output, limitations and per-prototype conclusions are in each member's
`README.md`. Numbers are single-machine, single-run medians and are **not** benchmarks of
TikTok's CDN.

**p05/p06 status:** designed only. No numbers, no binaries, no claims. Their acceptance criteria
are the contract they must meet if built.

## Reproducing

```powershell
$env:RUSTUP_HOME='D:\rust\rustup'
$env:CARGO_HOME='D:\rust\cargo'
$env:PATH='C:\Users\QuyetGuic\AppData\Local\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin;D:\rust\rustup\toolchains\stable-x86_64-pc-windows-gnu\bin;' + $env:PATH
cd D:\tiktok-rs\tlkt\research\prototypes
cargo build --release
.\target\release\p01_oauth_loopback.exe
.\target\release\p02_cache_bench.exe
.\target\release\p03_frame_path.exe
.\target\release\p04_range_prefetch.exe
```

`p01` needs no network egress and no TikTok credentials; it simulates the browser with a
local TCP client. `p02` writes to `%TEMP%\tiktokrs-p02` and deletes it. `p03` is pure CPU.
`p04` binds an ephemeral listener on `127.0.0.1` and talks to itself.

## What these prototypes deliberately do **not** do

* No request to any `tiktok.com` / `tiktokcdn.com` host, signed or unsigned.
* No OAuth token exchange (that needs `client_secret`; see p01 §Limitations).
* No media engine benchmark (GStreamer and libmpv are not installed on this host; GPU is a
  GeForce GT 420, so any GPU number would be unrepresentative).
* No claim about TikTok's actual CDN latency, HTTP/2 behaviour, or per-request overhead.

# ytm-rs Architecture Audit

**Subject:** `ytm-rs` v0.4.2, commit `8dca0ba`, GPL-3.0-only, edition 2024.
**Reference copy:** `C:\Users\QuyetGuic\AppData\Local\Temp\opencode\ytm-rs` (outside the deliverable tree).
**Audit date:** 2026-12-14. **Method:** source reading only; no build, no run.
**Purpose:** extract architectural lessons for TikTok-RS. **No ytm-rs code may be copied** — see
§8 (licence) before reading further.

---

## 1. Shape of the project

| Property | Value | Evidence |
|---|---|---|
| Crates | **one** binary crate, not a workspace | `Cargo.toml` (no `[workspace]` members) |
| Version / edition | 0.4.2 / 2024 | `Cargo.toml:3–4` |
| Licence | `GPL-3.0-only` | `Cargo.toml:5` |
| Source files | 133 `.rs` under `src/` | file count |
| Tests | **1,254** `#[test]` attributes | grep count |
| Vendored forks | 3 crates patched in: `epaint`, `souvlaki`, `winit` | `Cargo.toml:170–173` |
| UI | `eframe`/`egui` 0.37 with `glow` (OpenGL default) and optional `wgpu` | `Cargo.toml:16–17`, `src/renderer.rs:1–13` |
| Async | tokio 1.53 multi-thread | `Cargo.toml:41` |
| HTTP | reqwest 0.12 (native-tls, gzip, json, socks) | `Cargo.toml:26` |
| Video decode | **OpenH264 0.8 (CPU)** | `Cargo.toml:34` |
| Audio | rodio 0.22 + symphonia (AAC/MP4/MP3) | `Cargo.toml:28`, `:55` |
| Storage | **files + RON + JSON only; no SQLite** | `src/cache.rs:9` (`DIRS`), no `rusqlite` in `Cargo.toml` |
| Secrets | `keyring` 3.6, chunked | `Cargo.toml:95`, `src/vault.rs` |

**Finding A1 (fact).** ytm-rs is a *single crate with ~50 top-level modules* and three vendored
patches. It is not a workspace, has no internal crate boundaries, and therefore has no
compile-time enforcement of layering. The module graph is disciplined by convention only.

**Finding A2 (fact).** The project pays for its stability with vendored forks: `epaint` (text
layout/emoji atlas), `souvlaki` (MPRIS/Windows media controls), `winit` (X11 scale changes,
Windows move-repaint throttling). Each fork is a maintenance liability that must be rebased on
every upstream release. This is the strongest argument *against* copying the "single crate"
decision: ytm-rs compensates with in-tree forks because it cannot afford a platform abstraction
layer.

---

## 2. Runtime topology

```
┌──────────── UI thread (eframe) ─────────────┐
│ ui/mod.rs, ui/pages.rs — pure render + input │
│ holds an App state, never awaits             │
└───────────────┬──────────────────────────────┘
                │  mpsc: Req (UI → core)         ▲ mpsc: Resp (core → UI)
┌───────────────▼──────────────────────────────┴─┐
│ tokio runtime (multi-thread)                    │
│ src/backend.rs — one giant match over Req       │
│  116 Req variants (backend.rs:32)               │
│  → N Resp variants (backend.rs:587)             │
└───────┬───────────────┬───────────────┬─────────┘
        │               │               │
   api layer       media layer     persistence
 webmusic.rs      stream.rs        cache.rs
 innertube.rs     video.rs         vault.rs
 ytmapi.rs        audio.rs         model.rs
 login.rs         media.rs
```

**Finding A3 (fact).** The UI↔core protocol is a **hand-written enum bus**, not a trait
interface: `pub enum Req` at `src/backend.rs:32` (116 variants) and `pub enum Resp` at
`src/backend.rs:587`. Every new feature touches three places (variant, dispatch arm, UI match).

**Finding A4 (assessment).** This is the right *shape* — the UI never blocks, the core owns all
I/O — and the wrong *mechanism*. A 116-variant enum with a ~2,000-line `match` is a module
masquerading as a message type. TikTok-RS should keep "UI thread + async core + channel", but
replace the single enum with per-domain command/event types behind traits (see
`INTERFACE_CONTRACTS.md`).

**Finding A5 (fact).** `Req::SetCookie(String)` (`backend.rs:185`) is the entire login handoff:
the UI receives cookies from a webview and passes the raw cookie string into the core, which
calls `session_from_cookie` (`backend.rs:2652–2658`) and logs **cookie names only**
(`:2657`). Good hygiene, but it means the trust boundary is "whatever the webview handed us".

---

## 3. Authentication: webview cookie harvesting

| Step | Implementation | Evidence |
|---|---|---|
| Trigger | a child process mode `--login` opens a platform webview (WebView2 / WKWebView / WebKitGTK) | `src/main.rs`, `src/login.rs` |
| Harvest | read `SAPISID` (and friends) from the webview cookie jar on navigation | `src/login.rs` |
| Persist | chunked `keyring` entries | `src/vault.rs` |
| Use | `SAPISIDHASH <ts>_<sha1(ts + " " + SAPISID + " " + origin)>` header | `src/webmusic.rs` |
| Refresh | periodic session refresh thread ("as an open YouTube tab does") | `backend.rs:1375–1418` |

**Finding A6 (fact).** ytm-rs does **not** use OAuth. It replicates the web client's cookie
session and request signing. This works because YouTube's web client is the same client the user
could open in a browser, and because ytm-rs ships a signature solver (`src/jsc.rs`, QuickJS/EJS)
plus a `yt-dlp` fallback (`src/ytdlp.rs`) for the parts that change.

**Finding A7 (assessment — the most important lesson).** That architecture is **not portable to
TikTok**:
1. TikTok's web session is gated by a WAF JS challenge before any cookie is even issued
   (`TIKTOK_WEB_ARCHITECTURE.md` §2), and by request signatures (`X-Bogus`, `msToken`,
   `X-Gnarly`) that are actively rotated.
2. TikTok's Developer Terms prohibit reverse engineering and bypassing access measures
   (III.3(a), III.3(m)) and prohibit using Developer Services to replicate TikTok
   (III.3(p)) — see `LEGAL_AND_COMPLIANCE.md`.
3. A webview-cookie client cannot be distributed as a legitimate third-party app; it is a
   browser automation of someone else's session.

So the *pattern* (isolate auth behind a small interface, keep the secret out of the UI, refresh
in the core) transfers. The *mechanism* (harvest webview cookies, sign requests) does not.

---

## 4. Media path

```
YouTube /player (visionOS client)  →  progressive URL or HLS
        │                                   │
        ▼                                   ▼
   stream.rs: block reader            hls.rs: segment list
   BLOCK = 256 KiB, FIRST = 64 KiB,   one segment per block
   WORKERS = 4, RETRIES = 6
        │
        ▼
   video.rs: OpenH264 CPU decode  ──►  RGBA frames
   audio.rs: rodio + symphonia    ──►  output device
        │
        ▼
   renderer.rs: egui texture (glow by default, wgpu opt-in)
```

* `stream.rs:21–28` — `BLOCK 256 KiB`, `FIRST 64 KiB`, `WORKERS 4`, `RETRIES 6`; workers claim
  the first missing block at or after the reader's position, so start-up and seeks are served
  first (`stream.rs:3–8`).
* `innertube.rs:1–9` — the visionOS client is used for `/player`; the file notes that progressive
  URLs became ~1 MiB-limited (Nov 2026) and that HLS itag 234 is the fallback; it explicitly
  mirrors yt-dlp's `visionos` definition and says to update both together.
* `renderer.rs:1–4` — OpenGL is the default; wgpu is opt-in and "was measured at about three
  times the memory and five times the video memory (issue #42)".
* `video.rs` — **software** H.264 decode via OpenH264. No hardware decode path.
* `jsc.rs` / `ytdlp.rs` — signature solving and an external-binary fallback, i.e. the project
  accepts a non-Rust dependency to survive client changes.

**Finding A8 (fact).** ytm-rs is a **CPU-decode player**. It works because YouTube Music content
is small (audio-first, ≤1080p video) and because the app is a music player. A TikTok client at
1080×1920/60 fps with HEVC/H.264 variants cannot inherit this: the decode budget alone
(`NATIVE_VIDEO_RENDERING.md` §3) makes hardware decode a requirement, which means a platform
media engine (Media Foundation / VideoToolbox / VA-API) or libmpv, not a bundled software codec.

**Finding A9 (assessment).** The block reader is a reasonable default for *long* media but p04
shows it is not obviously right for 15–60 s clips: a second connection before the main GET adds
an RTT, and sequential completes sooner on fast links. Keep the mechanism, change the policy.

---

## 5. Persistence and caching

* `src/cache.rs:9` — a fixed `DIRS` list (cache subdirectories), `size()`, `clear()`,
  `dir_size()`, recursive `clear_dir()`. That is the whole cache subsystem: **directories of
  files**.
* Config and session blobs are RON/JSON documents held in memory and rewritten whole.
* No schema, no migration, no index, no transaction. Deleting the cache is `remove_dir_all`.
* Secrets live in the OS keyring (`vault.rs`), not on disk in plaintext.

**Finding A10 (fact).** There is no database and no query layer anywhere in ytm-rs.

**Finding A11 (assessment).** This is correct for a music client whose state is "a queue, a
playlist list, some liked songs". It is wrong for a feed: p02 measures a 25× cold-start penalty
and a 7× per-author-query penalty for a JSON document at 50k records, and the penalty grows with
the store. TikTok-RS needs SQLite for records and keeps files for documents — a split, not a
replacement.

---

## 6. UI layer

* `ui/mod.rs` + `ui/pages.rs` — immediate-mode egui; state lives in one `App` struct; the UI
  dispatches `Req` and polls `Resp`.
* Images: `image` crate (jpeg/png/webp), decoded off-thread, uploaded as egui textures.
* The vendored `epaint` exists because egui's text layout/emoji coverage was insufficient for
  non-Latin titles — evidence that a UI framework's *text stack* is a real product risk.
* Accessibility, IME, and high-DPI are handled by egui/winit, with the `winit` fork patching
  X11 scale changes and Windows move-repaint throttling.

**Finding A12 (assessment).** egui is an excellent fit for a dense, keyboard-driven music app
and a poor fit for a full-bleed, gesture-driven, video-first feed: no native scrolling physics,
no per-item recycling tuned for 60 fps full-screen video, no platform-native look. The choice is
defensible for ytm-rs and contentious for TikTok-RS (`ADR-0001`).

---

## 7. What transfers, what does not

| Concern | ytm-rs approach | Verdict for TikTok-RS |
|---|---|---|
| UI/core split | UI thread + tokio core + channels | **Adopt** the topology |
| Protocol | one 116-variant `Req`/`Resp` enum | **Replace** with per-domain traits/events |
| Auth | webview cookie harvest + request signing | **Reject** (ToS, WAF, signatures) |
| Secrets | OS keyring, chunked, names-only logging | **Adopt** |
| Stream reader | 64 KiB first + 4×256 KiB range workers | **Adopt mechanism, invert default** (p04) |
| Video decode | OpenH264 CPU | **Reject** (resolution/fps budget) |
| Audio | rodio/symphonia | **Adopt** for audio-only modes |
| Rendering | egui + OpenGL textures | **Partially** — keep GPU texture handoff, replace the shell |
| Storage | files only | **Split** — SQLite for records, files for documents |
| Platform glue | 3 vendored forks | **Reject** — design a platform abstraction instead (`ADR-0009`) |
| Signature solving | QuickJS + yt-dlp fallback | **Reject** — contractually prohibited for TikTok |
| Test discipline | 1,254 tests, in-module `mod tests` | **Adopt** — the single best thing in the repo |

---

## 8. Licence: read this before opening the source

ytm-rs is **GPL-3.0-only** (`Cargo.toml:5`). Consequences for this project:

1. **No code may be copied, translated, or paraphrased line-by-line** into TikTok-RS unless
   TikTok-RS is also GPL-3.0 and the authors accept that.
2. Architectural *ideas* (thread topology, "block reader", "keyring vault") are not
   copyrightable and were studied as ideas. Where this report cites a file and line, it cites
   **evidence of a design decision**, not a code fragment to reproduce.
3. The vendored `epaint`/`souvlaki`/`winit` forks are GPL-compatible upstreams but the forks
   themselves are ytm-rs's; do not vendor them.

**Finding A13 (decision input).** Any TikTok-RS deliverable that reuses ytm-rs source inherits
GPL-3.0. That is incompatible with a closed-source desktop product and with several app-store
and SDK licences. Treat ytm-rs as a **read-only case study**.

---

## 9. Audit conclusions

1. **A1/A2** — single crate + vendored forks is a maintenance strategy for a solo project, not an
   architecture to inherit. TikTok-RS should use a workspace with enforced boundaries.
2. **A3/A4** — keep the UI/core split, drop the mega-enum. This is the highest-value change.
3. **A6/A7** — the auth model is the part that must *not* be copied; it is both technically
   fragile against TikTok and contractually prohibited.
4. **A8** — the media stack must be replaced wholesale: hardware decode + a GPU render API, not
   a bundled software codec.
5. **A10/A11** — persistence must be split: SQLite for the feed, files for documents.
6. **A12** — the UI framework decision cannot be inherited either; egui's weaknesses are exactly
   where a video feed lives.
7. **A13** — the licence makes reuse illegal for a proprietary product. Everything valuable in
   this audit is a *pattern*, which is why the audit is written at the level of decisions.

**Confidence:** High for all file/line facts (read directly from the pinned commit); Medium for
performance characterisations (no build was run); High for the licence conclusion.

---

# V2 addendum — source-level findings added 2026-12-14

The V2 investigation re-read the two files that matter most for the new architecture: `login.rs`
(auth) and `video.rs` (media). It also revises one V1 conclusion (A8) against V2's TikTok evidence.

## 10. `login.rs` — how the reference authenticates (and why not to copy it)

**Finding A14 (fact).** `src/login.rs` (19,152 B) is a **child-process webview cookie harvester**:

1. `FLAG = "--login"`; the app relaunches itself as `ytm-rs --login <profile_dir>` because *"tao and
   winit crash when both pump windows in one process"* (module doc comment).
2. `child_main` builds a `wry` webview (WebView2 / WKWebView / WebKitGTK) with a `tao` window and
   opens the normal Google/Spotify sign-in page.
3. It waits for `PageLoadEvent::Finished` on the target site, then calls
   `webview.cookies_for(url)` and returns the cookie jar — **including HttpOnly cookies** — to the
   parent.
4. The parent persists the session (keyring/chunked, `vault.rs`) and uses the web client's cookie
   session; there is no OAuth.
5. `SAFARI_UA` is used to make the webview present a Safari user agent.

**Finding A15 (assessment — decisive for TikTok).** This pattern is **not transferable**:

* it requires the target site to be sign-in-complete in a webview the app controls;
* TikTok's sign-in is behind the same WAF/attestation layer, plus CAPTCHA providers (Arkose,
  hCaptcha, reCAPTCHA, captchami — E14), and the resulting cookies are bound to a client that can
  sign requests (`webmssdk.js`, E12);
* harvesting HttpOnly cookies is credential handling in all but name, and it is precisely the
  pattern `ADR-0014` forbids;
* the Safari UA is impersonation, not compatibility.

**What does transfer:** isolate auth in a separate component, never log cookie values, persist
secrets in the OS keyring, and make the UI unable to read them. Those are hygiene lessons, not a
mechanism.

## 11. `video.rs` — the media blueprint, in detail

**Finding A16 (fact).** `src/video.rs` (60,899 B) implements a complete CPU playback path:

| Concern | Implementation |
|---|---|
| Container | hand-written ISO-BMFF: `boxes()`, `find()`, `parse_track(moov)` at `:244`, `parse_index(sidx)` at `:285`, `parse_fragment` at `:318` |
| NAL conversion | `annex_b(sample, nal_len)` at `:400` |
| Decoder | `openh264::decoder::Decoder` + `DecoderConfig::new().flush_after_decode(Flush::NoFlush)` at `:579` |
| Frame queue | `READY = 12` (`:22`), `LATE = 0.05 s` (`:24`), `SEEK_BACK = 0.5 s` (`:26`) |
| Clock | audio engine status; frames are dropped when late, seeks when the audio clock jumps back |
| Colour | SPS VUI (`full_range`, BT.601/709) → software conversion → `egui::ColorImage` |
| Ambient | `glow_colors(frame)` at `:425` downsamples to a small grid for background tint |

**Finding A17 (assessment).** This is a **credible v1 blueprint** for TikTok's progressive MP4,
and it is why `ADR-0013` reverses V1's libmpv-first decision. The differences for TikTok-RS are:
container specifics (TikTok's `moov` layout, optional `sidx`), variant selection from
`bitrateInfo`, HTTP Range against a CDN, and a different clock (TikTok has no separate audio
stream API; audio is muxed AAC in the same MP4).

**Finding A18 (fact).** The file also contains a host-fallback download path
(`an_unreachable_host_falls_back_to_the_second_one`), i.e. the reference treats CDN host failure
as normal. TikTok's `UrlList` gives the same affordance; use `UrlList[0]` and only fall back on
transport failure, never on `403` (E19 shows `UrlList[2]` is 403).

## 12. Revision of V1 finding A8

V1's A8 said: *"A TikTok client at 1080×1920/60 with HEVC/H.264 variants cannot inherit this
[CPU decode]; hardware decode is a requirement."*

**V2 revision (assessment).** A8 is correct only for the **1080p60/HEVC** target. It is wrong as a
statement about v1:

* TikTok serves **progressive MP4 with Range** and **always includes an H.264 variant** (E19/E20).
* The observed H.264 variant is **540p at ~3.15 Mbps**, not 1080p60.
* p03 measures software YUV→RGB at 720×1280 as 7.25 ms scalar / 2.11 ms on 4 threads; 540p is
  smaller than that.
* The decode budget is therefore viable on an ordinary desktop CPU, and the reference proves the
  pipeline shape.

**What still stands:** 1080p60 HEVC is not a CPU-decode target; that is why `ADR-0013` keeps
libmpv/platform decoders as the upgrade path behind `VideoBackend`, and why the v1 UI labels the
quality honestly.

## 13. Additional V2 findings

**Finding A19 (fact).** The UI is not a thin egui app: ~1.4 MB of hand-written painting across
`ui/` plus `theme.rs`/`preset.rs`/`shader.rs`/`art.rs`. The visual quality is an engineering
investment, not a framework feature (`YTM_RS_UI_AUDIT.md` U1).

**Finding A20 (fact).** The single-crate layout remains a maintainability liability: ~50 top-level
modules, one 116-variant `Req` enum, no compile-time layering. V2's workspace is the direct
response (`RUST_CLIENT_ARCHITECTURE.md` §3).

**Finding A21 (assessment).** The reference's **test discipline** (1,254 `#[test]`s, in-module,
fixture-based) is its most transferable asset and costs nothing but habit. V2 adopts it.

**Finding A22 (fact).** The reference uses **no SQLite** (`cache.rs` is directories of files) and
**no OAuth**. Both are deliberate for a music client and both are wrong for a feed client
(`RUST_CLIENT_ARCHITECTURE.md` §8, `ADR-0014`).

---

**V2 confidence:** High for A14–A17/A19–A22 (read from the pinned commit); Medium for A18 (no
build); High for the licence conclusion. The addendum does not change A1–A13 except the A8
revision recorded above.

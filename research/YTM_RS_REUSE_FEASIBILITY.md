# ytm-rs Reuse Feasibility

**Question:** what, exactly, can a TikTok-Web-equivalent Rust client take from `ytm-rs`?
**Answer in one line:** its *ideas* — visual system, thread topology, media pipeline shape, test
discipline — and **none of its code**, because it is GPL-3.0-only.

Audit date: 2026-12-14. Sources: `YTM_RS_ARCHITECTURE_AUDIT.md`, `YTM_RS_UI_AUDIT.md`, and the
pinned source at `C:\Users\QuyetGuic\AppData\Local\Temp\opencode\ytm-rs` (commit `8dca0ba`,
v0.4.2).

---

## 1. The licence fact that governs every row

| Fact | Evidence |
|---|---|
| ytm-rs is `GPL-3.0-only` | `Cargo.toml:5` |
| It has no linking exception, no dual licence, no CLA offering one | `Cargo.toml`, `README` |
| Three crates are vendored forks (`epaint`, `souvlaki`, `winit`) and are also covered | `Cargo.toml:170–173` |

**Consequence.** Copying, translating, or line-by-line paraphrasing any ytm-rs source into a
non-GPL product creates a derivative work and obliges the whole product to be GPL-3.0. That is
incompatible with a proprietary desktop product and with several store/SDK terms. It is also a
poor fit for a project whose own licence is still undecided (`LEGAL_AND_COMPLIANCE.md` §6).

**Therefore the unit of reuse in this document is a *design decision*, not a file.** Where a row
says "reusable", it means "the mechanism is understood well enough to reimplement clean-room".
Where a row says "incompatible", it means "even the idea is wrong for this product".

If the project ever relicenses to GPL-3.0, every "REQUIRES NEW IMPLEMENTATION" row becomes
"REUSABLE WITH MODIFICATIONS" — but that trades the product's licence for engineering speed, and
is not recommended.

---

## 2. Classification of reuse units

Legend: **DR** directly reusable (as a design) · **RWM** reusable with modifications ·
**RNI** requires new implementation · **INC** incompatible.

| # | Unit | Class | What transfers | What must change | Licence note |
|---|---|---|---|---|---|
| 1 | UI thread + async core + channels | **RWM** | topology: UI never blocks; core owns I/O | replace one 116-variant enum with per-domain commands/events | topology is not copyrightable |
| 2 | Typed command/event protocol | **RNI** | the *shape* (typed events, bounded channels) | ytm-rs has a mega-enum (`backend.rs`); write per-service protocols | — |
| 3 | Design tokens as data | **RWM** | colours, radii, blur, motion, per-surface opacity as themeable values | define a smaller schema for TikTok surfaces; no `.ron` preset compatibility | token *schema* is a design idea; its concrete expression is GPL |
| 4 | Accent/palette extraction from imagery | **RWM** | 64×64 analysis, 12 hue bins, saturation/luma floors, accent + backdrop + readable-dim | reimplement; video frames replace album art | algorithm idea; code GPL |
| 5 | Frosted glass (down/up/show passes) | **RWM** | three-pass framebuffer blur, per-panel `Frost`, solid fallback | GL-only in ytm-rs; decide GL-first + tint fallback; crop to visible region | effect idea; shader code GPL |
| 6 | Animated background (domain-warp noise) | **RNI** | knowledge that a 64×64 grid-sampled warp is affordable | a TikTok client should use the **video frame** as the background, not an abstract warp; if wanted, derive from the original MIT upstream, not the GPL port | ytm-rs port is GPL |
| 7 | Squircle corners, soft shadows | **RNI** | visual target and parameters | reimplement with egui paths or a shader | code GPL |
| 8 | Browser-style middle-click autoscroll | **INC** | — | a snap-paged vertical feed has no continuous scroll to autoscroll; wheel/trackpad gestures replace it | n/a |
| 9 | Custom title bar / Windows notch | **RWM** | edge-to-edge window, draggable strip, native buttons | drop the Windows-specific notch geometry; per-platform native controls | code GPL |
| 10 | Text galleys, elision, tooltips, RTL fit | **RNI** | the *requirements*: cached layout, truncation, full-text tooltip, bidi | implement on supported egui; do not vendor `epaint` | code GPL; fork is a rebase tax |
| 11 | Block/range media reader | **RWM** | 64 KiB first block, N×256 KiB workers, first-missing-first | invert the default for short clips: sequential-first (p04) | mechanism idea |
| 12 | OpenH264 + hand-written ISO-BMFF parser | **RNI** | proof that CPU H.264 → `egui::ColorImage` works; SPS VUI colour handling; audio-clock timing | write a parser for TikTok's MP4 layout, with fuzzing; use the `openh264` crate's documented API, not ytm-rs's wrapper | `video.rs` is GPL; `openh264` crate is BSD-2-Clause |
| 13 | rodio + symphonia audio | **RWM** | AAC decode + device output; audio as clock | choose the same crates directly (MIT); write our own clock handoff | crates are MIT |
| 14 | Keyring vault, chunked secrets | **RWM** | OS keyring, names-only logging, refuse plaintext fallback | v1 has no secret; keep the pattern for any future auth | `keyring` crate MIT |
| 15 | Files-only cache (no DB) | **INC** | — | a feed needs SQLite records + files for blobs (p02) | n/a |
| 16 | One mega `Req`/`Resp` enum | **INC** | — | three-place edit per feature; replace | n/a |
| 17 | WebView cookie harvesting | **INC** | — | ToS + WAF + signing make it both fragile and prohibited; anonymous-first instead | n/a |
| 18 | QuickJS signature solver / `yt-dlp` fallback | **INC** | — | this is the exact boundary the project refuses to cross (`ADR-0011`) | n/a |
| 19 | Vendored `epaint`/`souvlaki`/`winit` forks | **INC** | — | use upstream and a platform abstraction; forks are permanent rebase cost | forks are GPL |
| 20 | Test discipline: 1,254 in-module tests | **DR** | the practice: tests beside code, fixtures, no network in unit tests | adopt as policy | practice is not copyrightable |
| 21 | Windows 11 Mica/Acrylic backdrop | **RWM** | `DWMWA_SYSTEMBACKDROP_TYPE`, build check ≥ 22621, transparent window | optional polish; do not make it a requirement | OS API, idea reusable |
| 22 | Focus ring, hover/press scale, morph loader | **RNI** | the interaction checklist | implement small, per-widget | code GPL |
| 23 | Lyrics/karaoke renderer | **INC** | — | TikTok has captions, not lyrics; WebVTT is a much smaller problem | n/a |
| 24 | Queue/playlist model | **RWM** | concept of a persisted ordered list | TikTok's feed is not a queue; keep for "saved" only | idea |
| 25 | GL default, wgpu opt-in | **RWM** | decision input: GL is lighter; wgpu is a compatibility path | re-measure with a 1080×1920 video texture | project comment, not code |

---

## 3. What the four classes mean in practice

### DIRECTLY REUSABLE (DR)

Only **practices** qualify: test discipline, and the habit of pinning decisions to evidence. There
is no file that can be dropped in. This is a deliberate consequence of the licence, not an
oversight.

### REUSABLE WITH MODIFICATIONS (RWM)

The mechanism is right, the implementation is not transferable. Typical work: reimplement the
idea with TikTok's data and constraints, in our own module, with our own tests. Examples: the
thread topology, the glass pass structure, the palette extraction, the block reader, the keyring
pattern.

### REQUIRES NEW IMPLEMENTATION (RNI)

The requirement is real but ytm-rs's solution is either GPL, framework-specific, or shaped for
music. Examples: the MP4 parser, the text stack, squircle/shadow painting, the video stage, the
feed pager.

### INCOMPATIBLE (INC)

The idea is wrong for this product, independent of licence. Examples: cookie harvesting (policy),
signature solving (policy), files-only storage (feed scale), mega-enum (maintainability),
autoscroll (paged feed), lyrics (wrong media type).

---

## 4. Effort estimate for the transferable set

Rough engineering estimate for a clean-room implementation of everything marked DR/RWM/RNI that
this project actually needs. Not a schedule; a sizing input for `IMPLEMENTATION_ROADMAP.md`.

| Work package | Size | Notes |
|---|---|---|
| Token system + theme file | S | ~1k lines + tests; highest leverage |
| Palette/ambient extraction | S | 64×64 analysis + blur |
| Glass passes + fallback | M | GL-first; measure; tint fallback |
| Text layout wrapper (elision, tooltip, bidi) | M | on egui primitives |
| Custom chrome + title bar | S | per-platform buttons |
| Feed pager + stage + overlays | L | the core new UI |
| Comment drawer + threads | M | new models, virtualised list |
| MP4 parser + H.264 decode + scheduler | L | the core new media work |
| Audio clock + volume normalisation | M | `symphonia` + `cpal` |
| SQLite store + asset cache | M | repositories + migrations |
| Capability model + degraded states | S | small but pervasive |

**Total:** roughly **2.5–4 engineer-months** for a polished anonymous client, excluding legal
review, branding, installers, and any authenticated mode. That is consistent with the V1 estimate
and is not reduced by the ytm-rs reference — the reference saves design time, not typing time.

---

## 5. What *not* to take, even as an idea

1. **The auth model.** WebView cookie harvest + request signing is the one thing that cannot be
   made compliant for TikTok, and it is the first thing a reviewer will notice.
2. **The fallback mindset.** `yt-dlp`/QuickJS fallbacks are a way to survive client changes by
   delegating to another project; this project's boundary forbids it.
3. **The fork strategy.** Vendoring `epaint`/`winit` is a solo-maintainer survival tactic. A
   workspace with a platform abstraction is the scalable version.
4. **The single-crate layout.** It has no enforced layering; the audit's A1/A4 findings are the
   reason `RUST_CLIENT_ARCHITECTURE.md` uses a workspace.
5. **Music-shaped navigation.** Sidebar + queue + now-playing is not a feed. Reusing the shell
   wholesale would produce a music app with videos in it.

---

## 6. Decision

**Adopt ytm-rs as a read-only design reference.** Implement clean-room. Record the borrowed
mechanism in the module's doc comment (e.g. "three-pass frost, inspired by ytm-rs, independently
implemented"). Keep a `NOTICE` file that credits the project for design inspiration without
claiming code reuse.

This is codified in `decisions/ADR_0002_YTM_RS_UI_REUSE.md`.

---

## 7. Revisit triggers

* The project relicenses to GPL-3.0 → re-run this table; several RNI rows become RWM.
* ytm-rs changes licence or adds a linking exception → re-evaluate.
* egui's text/emoji stack regresses → the RNI text work grows; do not respond by vendoring.
* A supported video-texture API lands in a declarative framework → re-open `ADR-0001`.

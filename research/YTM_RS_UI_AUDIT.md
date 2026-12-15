# ytm-rs UI Audit

**Subject:** `ytm-rs` v0.4.2, commit `8dca0ba`, GPL-3.0-only, edition 2024.
**Reference copy:** `C:\Users\QuyetGuic\AppData\Local\Temp\opencode\ytm-rs` (outside the deliverable tree).
**Audit date:** 2026-12-14. **Method:** source reading only; no build, no run, no screenshots.
**Purpose:** understand *how* the reference client achieves its visual quality, so the mechanics
can be reimplemented clean-room for a TikTok-shaped client. **No code may be copied** (GPL-3.0,
§8 of `YTM_RS_ARCHITECTURE_AUDIT.md`).

Confidence: **[F]** read directly from source · **[A]** inference from source · **[U]** unverified.

---

## 1. Size and shape of the UI layer

| Area | File | Bytes |
|---|---|---|
| App shell, navigation, top bar, player bar | `src/ui/shell.rs` | 206,899 |
| Pages (home, artist, album, playlist, search…) | `src/ui/pages.rs` | 305,140 |
| Reusable widgets (text, cards, covers, menus, pills) | `src/ui/widgets.rs` | 176,684 |
| App state, routing, command handling | `src/ui/mod.rs` | 194,323 |
| Custom window title bar / notch | `src/ui/titlebar.rs` | 87,924 |
| Middle-click autoscroll | `src/ui/autoscroll.rs` | 37,324 |
| Theme tokens (colour, fonts, motion) | `src/theme.rs` | 97,727 |
| Theme presets / design-token schema | `src/preset.rs` | 85,021 |
| Background shader (GLSL + WGSL) | `src/shader.rs` | 49,170 |
| Cover colour extraction | `src/art.rs` | 40,356 |
| Mica/Acrylic backdrop | `src/backdrop.rs` | 8,341 |
| Renderer selection (GL/wgpu) | `src/renderer.rs` | 6,864 |
| Now-playing, lyrics, karaoke, mini player | `ui/nowplaying.rs`, `ui/karaoke.rs`, `ui/mini.rs` | 160,366 / 222,018 / 186,371 |

**Finding U1 (fact).** The UI is ~1.4 MB of hand-written immediate-mode Rust plus two shaders.
There is no stylesheet, no declarative markup, and no widget library beyond egui primitives. The
quality comes from **custom painting and a token system**, not from a framework.

**Finding U2 (fact).** The visual system is data-driven: `preset.rs` defines ~40 serialisable
looks (`AppStyle`, `Chrome`, `GlassLook`, `Controls`, `CoverStyle`, `NavStyle`, `ChipStyle`,
`InputLook`, `FocusRing`, `TitleCard`…), and themes are files the user can edit. A theme can
change colours, radii, blur, motion, layout, and per-surface opacity.

**[A]** That is the single most transferable idea in the project: **design tokens as data**, with
a typed default and a file override, so the whole app can be re-skinned without code changes.

---

## 2. Colour

`theme.rs` fixes a small base palette and derives everything else:

| Token | Dark value | Role |
|---|---|---|
| `BG` | `rgb(12, 10, 14)` | window base under the animated background |
| `TEXT` | `rgb(242, 240, 245)` | primary text |
| `TEXT_DIM` | `rgb(178, 172, 186)` | secondary |
| `TEXT_FAINT` | `rgb(130, 124, 140)` | counts, hints |
| `RED` | `rgb(255, 48, 72)` | default accent until cover art supplies one |
| light mode | `BG_LIGHT rgb(246,244,248)`, `TEXT_LIGHT rgb(22,20,26)` | opt-in |

**[F]** A light/dark mode is a process-global atomic, and `set_mode` swaps egui's `Visuals` with
it. Now Playing is always dark, drawn over album art.

**[F]** Text colour can be overridden by a theme file (`F_TEXT`), and `on_text()` chooses black or
white by luma so a primary button stays readable on any accent. `menu_fill()` refuses a
transparent menu fill unless the frost shader is actually available and the fill stays legible.

**[A]** This is a mature treatment of the two hardest colour problems in a themed app: **contrast
on a user-chosen accent**, and **legibility of translucent surfaces**. A TikTok client inherits
both (accent from the video, glass over video).

---

## 3. Frosted glass

`shader.rs` implements real backdrop frost, not a fake translucent rectangle:

* three GL programs — `GLASS_DOWN` (downsample), `GLASS_UP` (blur/upsample), `GLASS_SHOW`
  (composite) — in `make_glass()`/`draw_frost()`;
* a `Frost` descriptor (`blur passes`, tint, brightness, radius) is applied per panel;
* `frost()`, `frost_contained()`, `frost_bright()` are the widget-facing API;
* `glass_ready()` is checked before any menu is made translucent; otherwise a solid tint stands in;
* the shader is **OpenGL-only**. The project's own comment says elsewhere the plain tint stands in
  (`preset.rs:1447`), i.e. wgpu mode loses real frost;
* `YTM_NO_GLASS` disables it for debugging.

**Finding U3 (fact).** Glass is a **three-pass framebuffer effect with a per-frame crop of the
visible region** (`visible_px`, `crop_px`, `blur_reach`), not a blur of the whole window. That is
why it is affordable.

**Finding U4 (assessment).** The effect is high-quality but platform-fragile: it depends on being
able to read the framebuffer behind a panel, which is natural in GL and awkward in wgpu/Metal/
Vulkan without an extra pass. For TikTok-RS, glass is a **v1 polish item with a solid-tint
fallback**, never a correctness dependency (`UI_VISUAL_DIRECTION.md` §5).

---

## 4. Ambient background and colour extraction

`shader.rs` also owns the animated background: a port of Kawarp, a 64×64 texture domain-warped by
two octaves of simplex noise, zoomed, vignetted, saturated and dithered, with a crossfade between
tracks. The warp is computed at grid corners and interpolated; the comment says per-pixel noise was
"most of what the window cost the GPU (#752)".

`art.rs` turns cover art into a palette and a backdrop:

* `SIZE = 64`, `HUE_BINS = 12`, saturation weight, accent luma floor;
* `Art` carries a small blurred backdrop, an accent, a tint, and a readability score;
* `glow_colors()`-style downsampling feeds the ambient light;
* `soften()` and box blur run in linear light, then convert back to sRGB;
* `readable_dim()` clamps how dim text may get over art.

**Finding U5 (fact).** The signature "album art colours bleed into the UI" effect is a 64×64
analysis plus a blur, not a full-resolution sample. It is cheap and it is the mechanic a video-first
UI wants even more than a music UI: **the current video tints the chrome**.

---

## 5. Layout and chrome

| Element | Measurement | Evidence |
|---|---|---|
| Sidebar width | `236.0` pt default, draggable `200–300`, persisted | `shell.rs` `SIDEBAR_W`, `SIDEBAR_RANGE` |
| Sidebar rail threshold | collapse to icon rail below a fitted width | `rail_w`, `is_rail` |
| Title bar | `56.0` pt custom row; Windows-style notch buttons 30×24, gap 2 | `titlebar.rs` |
| Player bar | docked or floating; `bar_height 72`, radius 18, margin 14 | `preset.rs` defaults |
| Card art | squircle option, soft shadow, hover play button | `widgets.rs` `squircle`, `card` |
| Menu | solid or frosted, minimum alpha 0.85 without frost | `theme.rs` `menu_fill` |

**Finding U6 (fact).** The app draws its own title bar (including Windows caption buttons in a
"notch"), with a classic mode and a fullscreen mode. This is a deliberate consumer-app choice: the
OS chrome is replaced so the background can run edge to edge.

**Finding U7 (assessment).** A custom title bar is directly applicable to a TikTok client (the
feed should reach the window edge), but the Windows-specific notch geometry is not portable; the
TikTok client should use a simpler draggable strip plus native buttons per platform.

---

## 6. Motion

* `SPEED = 0.65`: a transition written as 1 s runs in 0.65 s.
* `animation_time = 0.18 * speed() * fade()` for egui's own animations.
* User animation-speed multiplier `1.0–4.0` in 0.25 steps, plus an "Off" step.
* `ease_in_out` helper for value transitions; separate helpers for lyric timing that ignore the
  global speed.
* Theme files can shorten fades down to 0.3× (`fade()`), never to zero.

**Finding U8 (fact).** Motion is **globally scalable and theme-aware**, and the app distinguishes
"UI motion" from "content timing" (lyrics). A video client needs the same distinction: chrome
transitions obey the user's speed; video playback and captions do not.

---

## 7. Interaction details worth stealing as patterns

| Mechanic | What it does | Source |
|---|---|---|
| Middle-click autoscroll | browser-style: dead zone 14 pt, speed 5 pt/s + 0.04 accel, cap 6000 pt/s, 80 ms ease | `autoscroll.rs` |
| Focus ring | drawn around keyboard-focused controls, themeable | `widgets.rs` `focus_ring` |
| Hover/press scale | `hover_scale`, `press_scale` from the theme | `preset.rs` `Controls` |
| Elided-text tooltip | detects `is_elided` and shows the full string on hover | `widgets.rs` |
| Squircle corners | superellipse mask for covers/cards | `widgets.rs` `squircle` |
| Soft shadow | layered rounded rects, no shadow texture | `widgets.rs` `soft_shadow` |
| Morph loader | a shape morphs instead of a spinner (optional) | `preset.rs` `morph_loader` |
| RTL fitting | `rtl_fit` adjusts strings for right-to-left layout | `widgets.rs` |
| Reduced pointer distraction | pointer hides during playback (module) | `ui/pointer_hide.rs` |

**Finding U9 (assessment).** These are the details that make an immediate-mode app feel like a
consumer product rather than a debug tool. They are **patterns**, not code: each is a few dozen
lines to reimplement and should be on the UI roadmap.

---

## 8. Text

* Five named weight families (light, regular, medium, semibold, bold, extrabold) plus an icon
  font, registered with egui.
* `galley()`/`galley_wrapped()` build text layouts once and reuse them; `title_at_elided` handles
  truncation; `tip_if_elided` adds the tooltip.
* A vendored `epaint` fork exists because stock egui's text layout/emoji coverage was insufficient
  (evidence that the text stack is a real product risk).

**Finding U10 (fact).** The project treats text layout as infrastructure, with cached galleys and
explicit truncation/tooltip behaviour. A TikTok client needs the same for usernames, captions,
hashtags and comments in many scripts.

**Finding U11 (assessment).** **Do not vendor `epaint`.** If text quality is insufficient, prefer a
supported egui version, a well-maintained font, or a targeted patch proposed upstream. A fork is a
permanent rebase tax.

---

## 9. What the UI does *not* have (and TikTok needs)

| Need | ytm-rs state | Consequence for TikTok-RS |
|---|---|---|
| Vertical snap pager for full-screen video | none; pages scroll, one video "backdrop" | **new**: pager, snap physics, preload neighbours |
| Gesture inertia / trackpad swipe | wheel + middle-click autoscroll only | **new**: kinetic scroll, fling, rubber-band at ends |
| 9:16 stage with overlays | now-playing cover, not a video stage | **new**: letterbox, safe areas, action rail |
| Comment drawer with threads | `ui/comments.rs` exists but YouTube-shaped | **new**: TikTok thread model, two levels |
| Caption overlay | lyrics renderer is far richer than WebVTT needs | **reusable idea**, new renderer |
| Hover video preview | none | **new** (optional) |
| Accessibility audit | egui/AccessKit primitives; custom-painted widgets need explicit labels | **review required** |
| Virtualised 60 fps feed | lists exist, but not full-screen video recycling | **new** |

**Finding U12 (assessment).** ytm-rs is an excellent reference for **chrome, colour, glass, motion
and text**, and a weak reference for the **feed itself**. The feed is where the new work is.

---

## 10. Performance mechanics

| Mechanic | Why it matters |
|---|---|
| Repaint only on change | a music UI is mostly static; a video UI repaints continuously while playing |
| 64×64 art textures | palette/ambient work is negligible |
| Grid-sampled noise | background warp cost cut dramatically (project comment) |
| Region-cropped frost | blur cost proportional to visible panels, not window |
| Cached galleys | avoids re-layout per frame |
| GL by default | wgpu measured ~3× memory / ~5× video memory (project comment, issue #42) |

**Finding U13 (assessment).** The last row is the important warning: for a 1080×1920 texture
uploaded every frame, the renderer choice is not neutral. Native video must be measured on target
hardware, not assumed (`OPEN_QUESTIONS.md` Q11).

---

## 11. Licence boundary

ytm-rs is **GPL-3.0-only**. None of the following may be copied into a non-GPL product:

* the `shader.rs` GLSL/WGSL or the Kawarp port;
* the `art.rs` palette algorithm as written;
* the `theme.rs`/`preset.rs` token structs and defaults;
* `widgets.rs` painting code, `autoscroll.rs`, `titlebar.rs`;
* the vendored `epaint` fork.

What *is* transferable is the **design knowledge**: which effects exist, their parameters, their
failure modes, and the order in which to build them. That is what this audit records
(`YTM_RS_REUSE_FEASIBILITY.md`).

---

## 12. Conclusions

1. **U1/U2** — the quality is custom painting + tokens-as-data. Reimplement the token system first;
   it makes every later screen consistent.
2. **U3/U4** — glass is a real three-pass effect with a fallback. Plan for GL-first, tint fallback.
3. **U5** — 64×64 video-derived tinting is cheap and high-impact; build it early.
4. **U6–U9** — custom chrome, scalable motion, focus rings, elision tooltips and squircle corners
   are the "product feel" checklist.
5. **U10/U11** — invest in text layout; do not fork epaint.
6. **U12** — the feed, pager, stage, comment drawer and captions are new work; the reference does
   not shorten them.
7. **U13** — measure the real frame path on real hardware before committing to a renderer.

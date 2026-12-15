# UI Visual Direction

**Purpose:** define the visual target for the native Rust client: what "TikTok Web with a
different client implementation" should look like, and which parts are TikTok's information
architecture versus our own native treatment.

**Status:** direction for approval; no mockups were produced in this research phase.

Confidence: **[F]** observed web structure or published brand value · **[A]** design decision
proposed here · **[U]** unverified.

---

## 1. Thesis

> **The video is the interface. The chrome is a thin, legible layer over it.**

TikTok Web's identity is not its logo or its font; it is a **full-bleed vertical video stage**
with a small set of controls arranged around it:

* a left navigation rail,
* a centred search field,
* a right action rail (avatar, like, comment, bookmark, share, sound),
* bottom-left author/caption/hashtags/sound,
* a right-hand comment drawer.

The native client keeps that **information architecture exactly**, because that is what makes it
feel like TikTok, and replaces the browser's rendering with a native stage: correct colour, no
DOM, no MSE, no layout shift. On top of it, we add the one thing a browser cannot do well —
**the video tints the chrome**: the current frame is downsampled to 64×64, its accent and ambient
colour drive the glass, focus rings, and background falloff (`YTM_RS_UI_AUDIT.md` U5).

This is a *faithful client*, not a *pixel clone*. We do not copy TikTok's logo, wordmark, icon
set, proprietary fonts, or illustrations (`LEGAL_AND_COMPLIANCE.md` §7).

---

## 2. Layout

### 2.1 Wide window (≥ 1200 px)

```
┌──────────────────────────────────────────────────────────────────────────────┐
│  ▣  Search…                                              [ Log in ]  [ ⋯ ]   │ 56
├──────────┬──────────────────────────────────────────┬────────────────────────┤
│ For You  │                                          │                        │
│ Explore  │                                          │   Comments             │
│ Following│              ┌──────────────┐            │   ─────────            │
│ LIVE     │              │              │            │   @author              │
│          │              │   9:16       │            │   text…                │
│ ───────  │              │   video      │            │   ♡ 12   ↩ Reply       │
│ Profile  │              │              │            │   …                    │
│          │              │              │            │                        │
│          │              └──────────────┘            │   [ Add comment ]      │
│          │  @author · caption #tag ♪ sound          │   (disabled: sign-in)  │
│          │                          ♡  ↩  ↗  🔖  ●  │                        │
└──────────┴──────────────────────────────────────────┴────────────────────────┘
  240 px                 flexible, video max 9:16          360–420 px drawer
```

* **Nav rail:** 240 px expanded, 72 px icon rail below ~1100 px, hidden below ~760 px (bottom
  tab bar instead).
* **Stage:** the video is centred in the remaining column. Height = viewport − header − 32 px
  gutters; width = height × 9/16, capped so the metadata never overlaps the action rail.
* **Action rail:** overlays the stage's right edge, 48 px wide, 12 px gap; it must never cover
  the caption.
* **Comment drawer:** pushes the stage left (does not overlay it) at ≥ 1200 px; overlays from the
  right at narrower widths.
* **Header:** 56 px, search centred with a max width of 520 px.

### 2.2 Narrow window (760–1100 px)

The nav collapses to icons, the stage takes the full height, metadata moves under the video, and
the action rail stays overlaid. The comment drawer becomes a 380 px overlay with a scrim.

### 2.3 Minimum window (480–760 px)

Bottom tab bar (For You, Search, Profile), action rail at 44 px, comments as a bottom sheet at
70 % height. This is a desktop app, but it must not break when tiled.

---

## 3. Colour

Light is the default; dark is the alternate set. A video-first UI is unusable in a bright room
without a first-class light palette, and the light sheet is the look the client ships with. The
values below are **our tokens**, chosen to sit close to TikTok's public web palette without
copying its assets.

| Token | Dark | Light | Use |
|---|---|---|---|
| `bg/base` | `#0B0B0F` | `#F4F3F7` | window base |
| `bg/elevated` | `#16161C` | `#FFFFFF` | menus, sheets |
| `bg/overlay` | `rgba(0,0,0,0.55)` | `rgba(0,0,0,0.35)` | scrim over video |
| `text/primary` | `rgba(255,255,255,0.92)` | `#16161C` | titles, captions |
| `text/secondary` | `rgba(255,255,255,0.72)` | `#4A4752` | author, counts |
| `text/tertiary` | `rgba(255,255,255,0.50)` | `#7A7680` | hints, timestamps |
| `accent/brand` | `#FE2C55` | `#FE2C55` | like, primary action (**[F]** public brand red) |
| `accent/secondary` | `#25F4EE` | `#0FB8B2` | focus, progress (**[F]** public brand cyan) |
| `state/success` | `#2BD97C` | `#129A55` | available |
| `state/warn` | `#F2A33A` | `#A96400` | limited |
| `state/gated` | `#8A8A96` | `#6E6A78` | access-controlled |
| `state/error` | `#FF5A5A` | `#C62F3A` | failure |

**Rules**

1. **No pure white text on video.** Captions sit on a bottom gradient
   (`rgba(0,0,0,0)` → `rgba(0,0,0,0.65)`) so legibility does not depend on the frame.
2. **Accent follows the video, within limits.** The extracted accent is mixed 60/40 with
   `accent/brand`, and its luma is clamped to 90–200 (`art.rs` readable-dim idea). A bright yellow
   frame must not turn the heart into an unreadable blob.
3. **Gated is grey, not red.** Access-controlled is a normal state, not an error.
4. **Contrast:** body text ≥ 4.5:1 against its actual backdrop; large text ≥ 3:1. Glass panels get
   an opaque-enough fallback.
5. **No hairlines.** There are no 1 px borders or divider lines. Hierarchy comes from tonal surfaces
   (`bg/base` vs `bg/elevated`), spacing and rounded shapes, following the ytm-rs house style.

---

## 4. Type

| Role | Size / line | Weight | Notes |
|---|---|---|---|
| Video caption | 15 / 20 | 400 | 3 lines max, "more" expands |
| Author name | 16 / 22 | 600 | tappable |
| Action count | 12 / 14 | 600 | tabular figures |
| Nav item | 16 / 24 | 500 | icon + label |
| Section title | 18 / 24 | 700 | e.g. "Comments (2.4K)" |
| Comment body | 14 / 20 | 400 | 6 lines max then "view more" |
| Search field | 15 / 20 | 400 | |
| Empty-state title | 20 / 26 | 700 | |
| Empty-state body | 14 / 20 | 400 | max 60 characters per line |

**Font:** system UI stack (Segoe UI Variable / SF Pro / Inter) with a bundled OFL fallback
(e.g. Inter) for consistency across platforms. **Do not bundle TikTok's proprietary typeface.**
Numbers use tabular figures so counters do not jitter.

---

## 5. Shape, spacing, elevation

| Token | Value | Use |
|---|---|---|
| `radius/sm` | 10 | controls, keycaps |
| `radius/md` | 14 | nav rows, cards, menus |
| `radius/lg` | 22 | stage, sheets, drawers |
| `radius/full` | 999 | pills, avatars, search |
| `space/1` | 4 | tight gaps |
| `space/2` | 8 | icon-to-label |
| `space/3` | 12 | rail gaps |
| `space/4` | 16 | panel padding |
| `space/6` | 24 | section spacing |
| `shadow/menu` | 0 8 24 `rgba(0,0,0,0.35)` | floating menus |
| `shadow/stage` | 0 12 48 `rgba(0,0,0,0.45)` | the video plate (optional) |

**Squircle:** cards, covers, and the stage use a superellipse corner (ytm-rs `squircle` idea).
The stage is square-cornered in "cinema" mode and squircle in "framed" mode; both are themes.

**Glass:** menus, the comment drawer's header, the search dropdown and the top bar may frost the
content behind them. Frost is **optional and GL-first**; without it they use `bg/elevated` at
≥ 0.9 alpha. Never frost the caption area — it must stay readable over any frame.

---

## 6. Video presentation

| Property | Decision |
|---|---|
| Stage plate | the whole central panel minus 10 px, radius 12; it *is* the player (theater stage, not a phone frame) |
| Video plate | square corners (`CornerRadius::ZERO`); the stage owns the rounding, so a 12 px radius here would notch the frame where it meets the stage edge |
| Corner clipping | egui clips to rectangles only, so the four 12 px notches are repainted with the page colour after the plate and the scrims, keeping the rounding crisp whatever is inside |
| Fit | `contain` by default (whole frame, letterboxed with the ambient colour); `cover` is a setting |
| Background behind letterbox | the extracted dominant colour plus a pre-blurred copy of the current frame, filling the whole plate |
| Poster | the item's `cover`/`zoomCover` (E20), decoded at display size |
| Colour | honour the SPS VUI matrix/range (`NATIVE_MEDIA_ARCHITECTURE.md` §3.5) |
| Safe areas | caption/action rail never overlap the bottom 12 % or right 15 % of the video |
| Captions | overlay block 56 px above the plate bottom, max 2 lines, hashtags in `#FFD23F` |
| Controls | a 44 px bar at the plate bottom with a full-width 3 px progress line above it |
| Scrims | bottom gradient to 75 % black at the bar; the top scrim is tessellated along the 12 px corners so it never paints into the corner notches |
| Sound | mute state is global and visible; per-item loudness normalisation optional |
| Scrubbing | the thin progress bar above the control bar; hover shows a time tooltip |
| Next item | preload prefix + poster; do not preload audio |

**The stage is the only place a video is drawn.** No thumbnails animate except an explicit hover
preview, and that preview is a separate, muted, low-resolution decode with a hard time limit.

---

## 7. Motion

| Event | Duration | Curve |
|---|---|---|
| Hover/press on controls | 120 ms | ease-out |
| Menu/popover | 160 ms | ease-out, 4 px rise |
| Comment drawer | 220 ms | ease-in-out |
| Feed snap | 280 ms | cubic-bezier(0.2, 0.8, 0.2, 1) |
| Route change | 180 ms cross-fade | ease-in-out |
| Like burst | 420 ms | spring, 1.0 → 1.25 → 1.0 |
| Ambient tint change | 600 ms | linear |

**Rules:** motion is globally scalable (Off, 0.5×–2×); `prefers-reduced-motion` disables snap
animation and parallax but **never** stops video playback; nothing loops decoratively in
peripheral vision while a video plays.

---

## 8. Iconography and assets

* **Lucide icons** (24 px grid, 2 px stroke, round joins), bundled as a subset face
  (`crates/tiktok-ui/assets/fonts/lucide.ttf`, ISC; 31 glyphs). Icons are glyphs, not hand-drawn
  geometry and not a system symbol font: egui's default faces have no icon glyphs, so anything
  borrowed from the system renders as a tofu box on a clean machine. A unit test asserts every
  `Icon` mapping resolves to a glyph in the shipped face. Typical sizes: 19 px nav, 18 px header,
  22 px action rail, 12–16 px inline.
* **Icons are centred by ink, not by em box.** Upstream Lucide ships `hmtx.lsb = 0` while the
  outlines start at `xMin > 0` (166/1000 em for the bookmark), and the outlines themselves are
  not centred in the em. The subset script normalises `lsb = xMin` and `paint_icon` places the
  galley's tight `mesh_bounds` on the chip centre, so every icon — and the avatar initial — sits
  at the exact centre of its circle; a headless test tessellates all 32 icons and checks the ink
  centre within 0.6 px.
* **No TikTok logo, wordmark, or Splash screen.** The app's own mark is a neutral abstract shape.
  This is both a trademark requirement and a design opportunity (`LEGAL_AND_COMPLIANCE.md` §7).
* **Avatars** come from the API/CDN; a generated fallback uses the author's initial on a
  deterministic accent derived from `secUid` (not from personal data).
* **Empty-state illustrations** are simple geometric compositions in the token palette, not
  copies of TikTok's art.

---

## 9. Component specifications

### 9.1 Action rail

```
   ┌──────┐
   │  ◉   │   avatar 48 px, one cell on the rail's axis, `+` badge below
   ├──────┤
   │  ♡   │   40 px chip, 22 px icon, count on a 14 px line
   │2.4K  │
   ├──────┤
   │  💬  │
   │ 312  │
   ├──────┤
   │  🔖  │
   │ 88   │
   ├──────┤
   │  ↗   │   share
   ├──────┤
   │  ♪   │   sound disc, slow rotation while playing
   ├──────┤
   │  ⋯   │   more
   └──────┘
```

* One cluster is a 48 × 58 cell: a 40 px chip, a 4 px gap and a 14 px label line. The label is
  allocated *inside* the cell, so it can never reach the chip below; the gap between clusters is
  10 px.
* The rail is exactly 48 px wide and every cell — avatar included — is centred on that one vertical
  axis. The avatar is a 48 px cell, so its circle is the widest element in the column by design.
* Counts are `text/secondary`, 12 px, tabular.
* States: idle, hover (scale 1.08), pressed (0.96), active (accent), disabled (40 % alpha +
  tooltip). Gated actions are **disabled with a reason**, never silently inert.
* The rail sits 16 px from the stage's right edge and never closer than 24 px to the control
  bar, so the progress line and time read-out stay clear. Its height is derived from the cell
  count, so the column never overflows its own rect.

### 9.2 Caption block

* Bottom-left overlay, its bottom edge 56 px above the stage bottom (12 px above the control
  bar); width is 52 % of the stage, clamped to 280–620 px.
* `@handle · dd/mm/yyyy` (600, white) · caption (400, white) clamped to 2 lines with `…` and a
  "xem thêm" affordance; hashtags render in `#FFD23F`.
* A related-search pill follows the caption: magnifier + "Tìm kiếm #tag" on black 50 %, 190 α on
  hover, navigating to the search route.
* The whole block is hidden by the "Xóa chữ" quick control; expansion grows upward over the video
  with a scrim, and collapses on scroll.
* Text is selectable; links open the relevant route or the browser.

### 9.3 Comment drawer

* Header: "Comments (2.4K)" + close; a filter chip row is optional.
* Row: avatar 32, `@handle` (600), body, time, `Reply`, like count + heart.
* Threads: first 2 replies inline, "View N more replies" expands in place; no third level.
* Composer pinned at the bottom, visibly disabled with "Sign in on tiktok.com to comment" — the
  app does not collect credentials.
* Virtualised list; stable scroll position when replies expand.

### 9.4 Search

* Centred field, 520 px max, 40 px high, radius full, subtle border; `⌘K`/`Ctrl+K` focuses.
* Dropdown: up to 10 suggestions (E17) with a search icon; keyboard navigable; "Search for …"
  row first.
* Results surface: a capability state explaining that result pages require the web client, with
  an "Open on tiktok.com" action. Suggestions are labelled "Trending" when the keyword is not
  honoured (E17).

### 9.5 Profile

* Header: avatar 96, `@handle`, verified badge, `Following`/`Follow` (disabled with reason),
  stats row (`Following`, `Followers`, `Likes`) with string-encoded large numbers, bio with
  links, "Share" action.
* Tabs: Videos / Liked / Reposts; only Videos is meaningful, and its grid is gated (B2), so the
  panel is a designed empty state, not a spinner.
* Grid: 9:16 tiles, 3–5 columns by width, hover shows a muted preview and the view count.

### 9.6 Capability states (the product's signature)

| State | Visual | Copy pattern |
|---|---|---|
| `Available` | normal | — |
| `Limited` | small chip "Sample" | "Showing TikTok's public sample. The full feed requires the web client." |
| `AccessControlled` | grey panel, lock glyph, no red | "This needs TikTok's signed web session. [Open on tiktok.com]" |
| `Unverified` | dashed outline, question glyph | "Not verified in this build." |
| `Unavailable` | grey panel | "Not supported." (e.g. DRM) |
| `Empty` | friendly neutral illustration | "No comments yet." |

The distinction between *gated* and *empty* is the most important copy decision in the product.
Conflating them is what makes unofficial clients feel broken.

---

## 10. Accessibility

* Every interactive element has an accessible name; custom-painted icons are labelled.
* Focus is always visible (2 px `accent/secondary` ring, 2 px offset) and follows reading order.
* Keyboard: arrows/`J`/`K` navigate items, `Space` play/pause, `M` mute, `C` captions, `Esc`
  closes the topmost layer, `/` or `Ctrl+K` search.
* Captions are real text, not baked into the frame.
* Reduced motion, high contrast, and larger text settings are honoured.
* Colour is never the only carrier of state: gated states carry a glyph and text.
* The video stage has a text alternative: author, caption, and a "describe this video" slot is
  out of scope (no such API), but the metadata is exposed.

---

## 11. What we will not do

1. Copy TikTok's logo, wordmark, splash, icon set, or proprietary font.
2. Reproduce the exact pixel metrics of the web app; we match the **information architecture**,
   not the CSS.
3. Use red for access-controlled states; they are not errors.
4. Autoplay with sound; first launch is muted.
5. Animate thumbnails in a grid; only an explicit hover preview.
6. Put a spinner where a capability explanation belongs.
7. Fake a logged-in state or a full feed.

---

## 12. Design tokens (implementation sketch)

```rust
pub struct Tokens {
    pub colour: Colours,   // bg, text, accent, state
    pub radius: Radii,     // sm, md, lg, full
    pub space: Spacing,    // 4, 8, 12, 16, 24
    pub type_: TypeScale,  // caption, author, count, nav, title, body
    pub motion: Motion,    // hover, menu, drawer, snap, route
    pub glass: Glass,      // enabled, passes, tint_alpha, fallback_alpha
    pub stage: Stage,      // fit, max_width, gutter, caption_y, safe_bottom
}
```

Loaded from a default plus an optional theme file, exactly like ytm-rs's token system — but a
smaller schema, because a video client needs consistency more than customisation.

---

## 13. Acceptance criteria for the visual phase

1. A 1280×800 window shows the two real For You items, full-bleed, with readable captions over
   both a dark and a bright frame.
2. The action rail and caption never overlap on any aspect ratio from 4:3 to 21:9.
3. Opening comments animates in ≤ 250 ms and does not drop video frames.
4. Glass can be switched off at runtime with no layout change.
5. Every gated surface shows the correct state copy; no surface shows a spinner for a gated
   capability.
6. Keyboard-only navigation reaches every control with a visible focus ring.
7. The app is recognisably "TikTok-shaped" in a blind screenshot test, **without** using any
   TikTok-owned asset.

# UI Reuse Feasibility

**Question:** for each surface a TikTok-Web-equivalent client needs, what does ytm-rs already
teach us, and what must be built new?

Companion documents: `YTM_RS_UI_AUDIT.md` (what the reference actually does),
`YTM_RS_REUSE_FEASIBILITY.md` (licence and classification rules), `UI_VISUAL_DIRECTION.md` (what
the result should look like).

Classification (same vocabulary as the reuse audit): **DR** directly reusable design ·
**RWM** reusable with modifications · **RNI** requires new implementation · **INC** incompatible.

**Licence reminder:** ytm-rs is GPL-3.0-only. "Reuse" below always means *reimplement the design*,
never copy the file (`YTM_RS_REUSE_FEASIBILITY.md` §1).

---

## 1. Surface-by-surface

| # | TikTok Web surface | Closest ytm-rs analogue | Class | Gap that remains |
|---|---|---|---|---|
| 1 | App shell: left nav rail, logo, route switching | `ui/shell.rs` sidebar + rail collapse | **RWM** | Nav items and iconography are different; TikTok collapses to a narrow icon rail at <~1100 px |
| 2 | Top bar with centred search | `top_bar` + `search_box_layout` + suggestions dropdown | **RWM** | Search is central and prominent on TikTok; ytm's is a utility field. Suggestions data is real (E17), results are gated |
| 3 | For You feed (vertical, one item per screen) | none (pages scroll; no snap pager) | **RNI** | Pager, snap physics, neighbour preload, item recycling, keyboard/gesture navigation |
| 4 | 9:16 video stage | now-playing cover + video backdrop | **RNI** | Letterbox, object-fit, safe areas, overlay stacking, texture lifetime |
| 5 | Right action rail (avatar, heart, comment, bookmark, share, music disc) | `icon_button`, `pill`, `paint_disc`, `heart` | **RWM** | Vertical stack layout, counts, state animation, hit targets |
| 6 | Bottom metadata (author, caption, hashtags, sound) | `title_at`, `credit_line`, linked text | **RWM** | Hashtag/@mention link parsing from `textExtra`; two-line clamp + expand |
| 7 | Comment drawer (right panel, threads) | `ui/comments.rs` (YouTube-shaped) | **RNI** | TikTok thread model (two levels), reply expansion, likes count, composer disabled |
| 8 | Profile header (avatar, stats, bio, follow) | artist/album page header | **RWM** | StatsV2 string formatting (1.2M), verified badge, follow state (`author.relation`) |
| 9 | Profile video grid | `pages.rs` shelves/cards | **RWM** | Grid layout + hover preview; **data is gated** (B2), so the panel is an empty state |
| 10 | Video detail page | now-playing + comments side panel | **RWM** | URL grammar, back/forward, deep-link resolution from cache |
| 11 | Explore / Discover | home shelves | **RWM** | Category chips from the SSR page (E04); no item data |
| 12 | Settings (appearance, playback, privacy, cache) | settings pages + theme editor | **RWM** | Smaller scope; token editor is optional |
| 13 | Menus, dialogs, toasts, context menus | `widgets.rs` menus/popups/modals | **RWM** | Reimplement on egui popups; keep the interaction rules |
| 14 | Empty / limited / access-controlled states | ytm has offline/error states | **RNI** | This product needs a *first-class* language for "available / sample only / gated / unverified" |
| 15 | Caption overlay | lyrics renderer (far richer) | **RWM** | WebVTT parse, positioning, on/off, language choice; not karaoke |
| 16 | Player controls (play/pause, seek, volume, mute) | player bar transport | **RWM** | TikTok shows minimal controls; tap-to-pause, scrub preview |
| 17 | Share sheet (copy link, system share, embed) | context menu + `open` | **RWM** | oEmbed HTML preview in a sandboxed surface (E06) |
| 18 | Notifications / DMs | none | **INC** | Gated (B2+B4); render unavailable, do not build a fake inbox |
| 19 | LIVE | none | **INC** | Unverified (Q9); out of v1 |
| 20 | Upload / create | none | **INC** | Out of scope: a viewer client, not a publisher |
| 21 | Onboarding / age gate | none | **RNI** | A video feed with mature content needs an age gate (product/legal requirement) |

**Count (21 surfaces):** **13 RWM**, **5 RNI**, **3 INC**. There is **no DR row** because no ytm-rs
file may be copied. In terms of effort, roughly **40 %** of the UI is adaptable design, **45 %** is
new, **15 %** is deliberately absent.

---

## 2. Component-level reuse map

| Our component | Start from (design) | Reimplement because |
|---|---|---|
| `theme.rs` (tokens) | ytm `theme.rs` + `preset.rs` token categories | GPL; and TikTok needs fewer knobs and video-derived accents |
| `widgets/glass.rs` | ytm `shader.rs` frost passes | GPL; GL-only; needs a tint fallback |
| `widgets/cover.rs` | ytm `widgets.rs` paint_cover / squircle | GPL; add video poster + hover preview |
| `widgets/text.rs` | ytm galley/elision/tooltip behaviour | GPL; build on supported egui |
| `shell/nav.rs` | ytm sidebar/rail | GPL; TikTok nav model |
| `shell/titlebar.rs` | ytm custom title bar | GPL; simpler per-platform strip |
| `feed/pager.rs` | — (none) | new: snap pager |
| `feed/stage.rs` | ytm now-playing video backdrop **idea** | new: 9:16 stage + overlays |
| `feed/actions.rs` | ytm heart/icon button **visual** | new: vertical rail + state |
| `comments/panel.rs` | ytm comments **layout** | new: TikTok threads |
| `profile/header.rs` | ytm artist header **layout** | new data model, stats formatting |
| `states.rs` | — | new: capability-aware empty states |
| `captions.rs` | ytm lyric positioning **idea** | new: WebVTT |

---

## 3. What is genuinely new (the new half)

1. **The pager.** One item per viewport, snap on wheel/trackpad/keys, preload the next two items,
   cancel preload on reversal, restore position on back. This is the product.
2. **The stage.** A 9:16 texture with correct colour, letterboxing, overlays that never intercept
   clicks meant for the video, and a stable layout while the frame size changes.
3. **The comment drawer.** Two-level threads, lazy replies, cursor paging, a composer that is
   visibly disabled with a reason.
4. **The capability state language.** Every gated surface must look intentional, not broken:
   "sample only", "requires the web client", "unverified". This is design work, not a spinner.
5. **Search surface.** Real suggestions (E17), no results (B2); the empty state must explain the
   difference.
6. **Caption overlay + settings.**
7. **Onboarding/age gate.**

---

## 4. What is deliberately absent

| Absent | Why |
|---|---|
| Upload/create flow | viewer client, and publishing routes are out of scope (`API_CAPABILITY_MATRIX.md` §7) |
| DM / notifications UI | gated by session + attestation (B2+B4); a fake inbox is worse than none |
| LIVE player | unverified; different media stack (HLS/WebRTC) |
| Login form | the app must never collect TikTok credentials (`SECURITY_RESEARCH.md` S12) |
| In-app web browser | would turn the client into a WebView wrapper; external browser only |
| "Retry until it works" affordances | the gate is not a transient error; retry loops are both dishonest and abusive |

---

## 5. Interaction parity checklist

Derived from the TikTok Web surfaces observed and from the ytm-rs interaction audit:

- [ ] Wheel/trackpad moves exactly one item, with snap and no accidental double-advance.
- [ ] `J`/`K` or arrow keys move between items; `Space` toggles play; `M` mutes.
- [ ] Click/tap on video toggles play; controls fade after inactivity.
- [ ] Comments open as a right drawer on wide windows, a sheet on narrow ones.
- [ ] `Esc` closes drawer → then clears search → then leaves fullscreen.
- [ ] Back/forward follow the URL grammar (`/@u/video/id`, `/tag/x`, `/search?q=`).
- [ ] Every action that is gated shows a reason on hover/focus, not a dead button.
- [ ] Focus ring visible on every interactive element; tab order follows reading order.
- [ ] Reduced-motion setting disables parallax/snap animation but not playback.
- [ ] Captions can be turned on/off and remember the choice per language.
- [ ] Volume and mute persist across items; per-item loudness normalisation is optional.
- [ ] Loading a new item never blanks the previous frame until the new one is ready.

---

## 6. Risk register for the UI

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Immediate-mode UI cannot hit 60 fps with a 1080p texture | Medium | High | measure early (Q11); decode/convert off-thread; upload once per frame |
| Glass is too expensive over video | Medium | Medium | region-cropped blur; cap passes; tint fallback |
| Text quality (CJK/emoji/RTL) regresses | Medium | High | test matrix early; supported fonts; no fork |
| Pager physics feel wrong | Medium | High | prototype with real clips; tune snap/easing; keyboard fallback |
| Accessibility gaps in custom-painted widgets | High | Medium | label every widget; AccessKit audit before beta |
| Capability states look like bugs | High | High | design review of every empty/limited state; copy deck |
| Scope creep toward a full TikTok clone | High | High | roadmap gates; absent list is binding |

---

## 7. Bottom line

ytm-rs shortens the **chrome, colour and motion** work and does **not** shorten the **feed, stage,
comments or media** work. The honest split is: borrow the design language, rebuild everything,
and spend the saved time on the pager and the capability states — the two things the reference
cannot teach.

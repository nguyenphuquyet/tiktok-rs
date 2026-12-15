# ADR_0002 — ytm-rs UI Reuse

**Status:** Accepted (2026-12-15, by the project owner)
**Date:** 2026-12-14 (revised 2026-12-15)
**Deciders:** architecture research, project owner
**Supersedes:** `ADR-0001-ui-framework.md` (Slint choice) for the v1 UI framework
**Related:** `YTM_RS_UI_AUDIT.md`, `YTM_RS_REUSE_FEASIBILITY.md`, `UI_REUSE_FEASIBILITY.md`,
`UI_VISUAL_DIRECTION.md`, `YTM_RS_ARCHITECTURE_AUDIT.md` A12

> Filename note: this ADR uses the exact requested name `ADR_0002_YTM_RS_UI_REUSE.md`. It is
> **not** `ADR-0002-async-runtime.md`, which already exists; both coexist.

---

## Context

The project needs a native UI for a full-bleed, video-first feed, plus ordinary chrome (search,
profile, comments, settings). The reference client `ytm-rs` is a mature native Rust desktop app
whose visual quality is well documented in `YTM_RS_UI_AUDIT.md`: token-driven theming, real
frosted glass, colour extraction from artwork, custom chrome, scalable motion, and a large set of
hand-painted widgets.

Three questions must be answered together:

1. **What may be reused from ytm-rs?**
2. **In which UI framework?**
3. **What must be built new?**

### Constraint that decides (1)

`ytm-rs` is **GPL-3.0-only** (`Cargo.toml:5`). The project owner has now decided that this client
will be released under a **GPL-3.0-compatible licence**, so a GPL-3.0 derivative is acceptable.
Reusing and adapting ytm-rs UI code is therefore permitted, provided the licence and attribution
obligations are met. The earlier "no code reuse" assumption applied only while the product licence
was undecided; it no longer does.

### Constraint that decides (2)

V1's `ADR-0001` chose Slint on the strength of its widget set and accessibility, with an explicit
fallback to egui if a one-week spike failed. That spike was never run (no production work was
allowed). In V2, the only *evidence* of the target visual system running natively is egui-based:
the reference implements glass, ambient tinting, custom chrome and 60 fps-capable painting in
egui. Choosing Slint now would mean rebuilding all of that on an unproven video-texture path.
Choosing egui means rebuilding the same mechanics **clean-room**, on a path with demonstrated
feasibility.

---

## Decision

### 1. Reuse the design and, where useful, adapt the code

Adopt ytm-rs as a **reference and a source of techniques**. Both design-level inspiration and
adapted code are allowed, under GPL-3.0 terms:

* **Adopt:** the token-system approach (typed tokens + optional theme file), the visual hierarchy
  of glass/ambient tint, the interaction checklist (focus rings, elided-text tooltips, hover/press
  scale, squircle corners), the "UI motion is globally scalable" rule, and the test discipline.
* **Adapt with attribution:** layout patterns, frosted-glass math, palette extraction and painting
  helpers, the custom title strip, and the Inter font stack. Any file that carries adapted
  ytm-rs code keeps a header pointer to the upstream file and its GPL-3.0 licence.
* **Keep out of scope:** the vendored `epaint`/`souvlaki`/`winit` forks, the mega-`Req`/`Resp`
  enum, the files-only cache, cookie-harvest auth, and the QuickJS/`yt-dlp` fallbacks. Those are
  either unrelated to the shell or violate the project's capability and security rules.
* **Still build fresh:** this client's routes, capability model, shell composition, pager, and
  fixture pipeline. Reused technique never replaces the domain model.

### 2. UI framework for v1: `egui`/`eframe` + `glow`

* Use egui (pinned, supported release) with the OpenGL backend as the default, and `wgpu` as an
  opt-in compatibility path — the same shape the reference uses.
* The video frame is an `egui::TextureHandle` drawn into a letterboxed 9:16 stage.
* Keep the UI crate free of network, database, and decoder dependencies (enforced by
  `cargo tree`).
* **Slint remains a documented escape hatch**, not the default: if the accessibility gate
  (§Consequences) cannot be met on egui, re-open `ADR-0001` with a spike, not a rewrite.

### 3. Design system first

The first UI deliverable is `theme.rs` + `tokens.rs` + a gallery screen that renders every token,
state and component in isolation. No feature screen is built before the gallery is signed off.
This is the lesson of the reference: consistency comes from tokens, not from discipline.

---

## Alternatives considered

| Option | Why rejected |
|---|---|
| **Copy ytm-rs UI code** | Now allowed because the product will be GPL-3.0-compatible; tracked in `NOTICE` and marked in file headers |
| **Keep Slint (V1 ADR-0001)** | No evidence for the external video texture path; would require a spike before any UI work; licence tier is a business dependency |
| **egui + wgpu only** | wgpu measured ~3× memory / ~5× video memory in the reference; keep GL default, wgpu opt-in |
| **iced / Qt / GTK** | No reference evidence for this visual system; larger rewrite risk; Qt adds a C++/licence layer |
| **Declarative web-tech UI (Tauri)** | A web UI; conflicts with the native-client objective |
| **No reuse at all (ignore ytm-rs)** | Wastes the most relevant native-desktop evidence available; the audit shows which mechanisms are cheap and which are traps |

---

## Consequences

**Positive**

* The riskiest UI questions (can immediate-mode Rust look like a consumer product? can glass and
  ambient tint run over video?) have a demonstrated answer, and the strongest techniques can be
  carried over directly instead of re-derived.
* The GPL-3.0-compatible release keeps reuse lawful and predictable.
* A token-first build makes the 20+ TikTok surfaces consistent and themeable.
* The UI can start before the media backend is finished, using synthetic frames.

**Negative / risks**

| Risk | Severity | Mitigation |
|---|---|---|
| Accessibility of custom-painted widgets | **High** | label every widget; AccessKit audit; keyboard-only test pass before beta; Slint escape hatch |
| 60 fps with a 1080p texture on weak GPUs | High | measure early (Q11); upload once/frame; decode off-thread; resolution cap |
| Glass is GL-only | Medium | tint fallback; glass toggle; never a correctness dependency |
| Text quality for CJK/emoji/RTL | Medium | font matrix early; supported egui; **no vendored fork** |
| Design drift toward a music-app look | Medium | `UI_VISUAL_DIRECTION.md` acceptance tests; blind screenshot test |
| Missing attribution for adapted code | Medium | `NOTICE`, per-file provenance headers, and the CI grep for distinctive identifiers |
| Upstream licence drift | Low | Pin the reference commit; re-check `Cargo.toml` licence on upgrade |

**Neutral**

* The product will not share ytm-rs's plugin-free simplicity; a workspace and a capability model
  add structure that the reference does not have.

---

## Compliance rules (binding)

1. Adapted ytm-rs code is permitted under GPL-3.0. Every adapted file names the upstream file it
   derives from and keeps the GPL-3.0 notice.
2. Third-party assets are attributed: bundled Inter fonts are SIL OFL 1.1, with the licence text in
   `crates/tiktok-ui/assets/fonts/LICENSE-inter.txt`.
3. Design inspiration and adapted code are credited in `NOTICE`.
4. A CI check still greps for distinctive ytm-rs identifiers (e.g. `Frost`, `GlassLook`, `Kawarp`,
   `SIDEBAR_W`) in `crates/`. The check is a provenance guard so adapted code is deliberate rather
   than accidental; the project uses its own names (`glass`, `BackdropBlur`, `accent_brand`).
5. The shipped binary must carry a GPL-3.0-compatible licence and a source offer before release.

---

## Evidence

* `[F]` ytm-rs licence GPL-3.0-only — `Cargo.toml:5`.
* `[F]` UI inventory and mechanics — `YTM_RS_UI_AUDIT.md` §1–§10.
* `[F]` V1 Slint decision and its unrun spike — `ADR-0001-ui-framework.md` §6.
* `[A]` egui is sufficient for the visual target — demonstrated by the reference; not yet
  demonstrated for a 1080×1920 video stage on this hardware.
* `[U]` Slint's external-texture path and licence tier — not tested in this phase.

---

## Revisit triggers

1. Accessibility audit fails on egui and cannot be fixed with labels/focus work → run the Slint
   spike from `ADR-0001`.
2. A 1080p60 video stage cannot hold frame time on the reference hardware → change the renderer
   strategy (dedicated surface), not necessarily the framework.
3. ytm-rs relicenses or adds a linking exception → re-run `YTM_RS_REUSE_FEASIBILITY.md`.
4. egui's text stack regresses on CJK/emoji → evaluate a supported alternative, not a fork.

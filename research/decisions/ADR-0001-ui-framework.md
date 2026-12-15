# ADR-0001 — UI Framework

**Status:** **Superseded by `ADR_0002_YTM_RS_UI_REUSE.md`** (V2, 2026-12-14). Retained as history.
Original status: Proposed (provisional until the spike in §6 passes).
**Date:** 2026-12-14
**Deciders:** architecture research (recommendation for human approval)
**Related:** `TECHNOLOGY_SELECTION.md` §3, `NATIVE_VIDEO_RENDERING.md`, `YTM_RS_ARCHITECTURE_AUDIT.md` A12

---

## Context

The UI must present a vertical, video-first feed with a large texture updating at up to 60 fps,
plus ordinary chrome (settings, lists, forms, dialogs). It must run on Windows, macOS, and Linux,
be accessible, handle CJK/RTL text, and never embed a web engine (the project forbids a web-engine
playback workaround, and a webview UI would be a web app).

ytm-rs chose egui and found it workable for a dense music app, but had to vendor `epaint` to fix
text/emoji coverage — evidence that a UI framework's *text stack* is a product risk
(`YTM_RS_ARCHITECTURE_AUDIT.md` §6).

## Decision

Use **Slint** for application chrome and **`winit` + `wgpu`** for the window/GPU device, with the
video frame presented as a native texture item owned by our renderer.

Provisional conditions (see §6): a one-week spike must show 1080×1920@60 presentation with no
extra full-frame copy and correct colour on all three platforms.

## Alternatives considered

| Option | Why rejected |
|---|---|
| **egui** | Immediate mode; no native scroll physics/gesture inertia, weak accessibility, dense-app feel; would need a custom widget layer for a consumer product |
| **iced** | Good architecture, but a smaller widget ecosystem and its custom-shader surface is still awkward for video |
| **Qt via cxx** | Mature and accessible, but C++ build complexity, large deployment, and LGPL/commercial terms on top of an already complex licence stack |
| **Tauri / WebView / Electron** | A web UI; forbidden as a playback workaround, opaque iframe for video, 100 MB runtime, no offline |
| **gtk-rs** | Strong on Linux, weak/uneven on Windows/macOS; theming and packaging burden |

## Consequences

**Positive**

* Declarative UI with a real widget set, layout, and animation model; view models stay in Rust.
* A GPU-native texture item fits the media pipeline (`NATIVE_RENDERING` §2–4).
* Better accessibility story than immediate-mode options.

**Negative / risks**

* Younger ecosystem; fewer answers and examples than egui/Qt.
* Licence tier is a business decision: GPLv3 requires source disclosure; the free Individual tier
  has a device/year ceiling; organisations need a paid plan
  (`https://slint.dev/pricing`, observed 2026-12-14).
* Custom texture integration (external wgpu texture into a Slint item) must be proven, not assumed.
* Adds a `.slint` compilation step and a second language (the DSL) to the build.

## Evidence

* `[F]` Slint pricing/licence tiers, 2026-12-14.
* `[F]` ytm-rs vendored `epaint` for text layout/emoji (`Cargo.toml:170–173`, comments at
  `:149–153`), demonstrating that text quality is a real cost.
* `[A]` (M) The performance claim is unverified: no Slint build was run on this host.

## Spike (must pass before acceptance)

1. Window with a Slint UI and an external `wgpu` texture updating from a synthetic 1080×1920
   NV12→RGB shader at 60 fps for 10 minutes.
2. CPU time per frame in the UI thread < 4 ms; no full-frame `copy_texture_to_buffer`.
3. Colour check with bars + skin tones.
4. DPI change and window resize during playback.
5. Ship a 20 MB binary on Windows and launch in < 1.5 s warm.

**Failure path:** fall back to **egui + `egui_wgpu` paint callback**, which is proven (ytm-rs) and
costs accessibility/scroll quality but not correctness. Record the fallback in an ADR amendment.

## Revisit triggers

* Spike fails any of (1)–(5).
* Slint licence terms change or the project's distribution tier becomes unclear.
* A platform's accessibility requirements cannot be met.

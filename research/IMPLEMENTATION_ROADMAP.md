# Implementation Roadmap

**Status:** proposal for human approval. No production code exists; this is the plan that would
start after the research package is accepted.

**Principle:** every phase ends with a **runnable demo** and **verification criteria**, and the
capability boundary is present from phase 0 — not retrofitted.

Effort is in engineer-weeks for one experienced Rust engineer; it is a sizing tool, not a promise.

---

## 0. Ground rules

1. **No phase implements attestation, signing, WAF solving, CAPTCHA interaction, credential
   collection, or whole-jar cookie capture** (`ADR-0011`, `ADR-0014`). The **opt-in** authenticated
   phase (Phase 8) may capture identity cookies only, under `ADR-0015`; a proposal to cross that
   line stops the roadmap and returns to human review.
2. **No phase depends on the official Developer API.** If credentials are ever granted, that is a
   separate, additive workstream (`ADR-0012` §Revisit).
3. **No default phase embeds a web engine.** Phases 0–7 use the external browser only. Phase 8 is
   the single, conditional exception: a disposable login WebView, destroyed after handoff.
4. **Fixtures first.** A parser or media feature is built against a recorded fixture before it is
   pointed at the live edge.
5. **Capability states are part of "done".** A gated surface with a spinner is not done.

---

## 1. Phase overview

| Phase | Name | Effort | Ends with |
|---|---|---|---|
| 0 | Foundations and spikes | 2 w | workspace + CI + capability map + measured spikes |
| 1 | Shell and design system | 2 w | navigable window, token gallery, honest empty states |
| 2 | Read data plane | 3 w | real For You sample, profile header, comments, suggestions |
| 3 | Native playback | 4 w | real H.264 clip playing in the 9:16 stage |
| 4 | Feed experience | 3 w | snap pager, action rail, captions, preloading, history |
| 5 | Comments, search, profile | 3 w | threaded comments drawer, suggestions, profile surfaces |
| 6 | Polish and accessibility | 3 w | glass, ambient tint, settings, a11y pass |
| 7 | Hardening and release readiness | 4 w | fuzzed, measured, packaged, legally reviewed |
| 8 | **Authenticated mode (conditional)** | 4 w | opt-in isolated-WebView login, multi-account, gated by legal + tests |

**Total:** ~22 engineer-weeks for the anonymous product (P0–P7), excluding legal counsel turnaround
and app-store review. Phase 8 is **+4 w and is not committed**; it starts only if its gates pass and
may be cancelled without affecting the anonymous product.

---

## 2. Phase 0 — Foundations and spikes (2 w)

**Scope**

* Create the workspace (`core`, `parser`, `web`, `app`, `store`, `media`, `ui`, `platform`,
  `telemetry`, binary) with the dependency rules from `RUST_CLIENT_ARCHITECTURE.md`.
* CI: build, test, clippy, `cargo deny`, `cargo audit`, `cargo tree` assertions, no-bypass greps.
* Copy the research fixtures into `tests/fixtures/` (read-only).
* Implement the capability map with the `AccessControlled` defaults and its test.
* Implement `Fetch::Challenge` classification against the 1,462-byte WAF stub.
* Mock server (`wiremock`) returning the saved `/foryou` HTML, comment JSON, and a WAF stub.
* **Spikes (timeboxed, throwaway):**
  1. `openh264` decodes a real recorded GOP and produces a correct first frame.
  2. An egui window presents a 1080×1920 texture at 60 fps on the available hardware; record
     frame time, CPU, RSS.
  3. The pager feel prototype: wheel/trackpad → snap; measure perceived latency.
  4. Frost passes over a video frame: cost per panel.
  5. Island parse of `foryou.body.txt` → 2 items with correct fields.

**Deliverables:** workspace, CI green, capability test, spike report with numbers.

**Exit criteria:** all five spikes have a pass/fail result; the renderer and media decisions are
confirmed or the ADRs are amended before phase 1. **This is the first go/no-go gate.**

**Risks:** the host GPU (Fermi) is not representative (Q11); the spikes may need a second machine.

---

## 3. Phase 1 — Shell and design system (2 w)

**Scope**

* `theme.rs` + `tokens.rs` + a **token gallery** screen: colours, type, spacing, radii, states.
* Window shell: custom title strip, nav rail (expanded/rail/hidden), route enum, back/forward.
* Route placeholders for For You, Explore, Following, Profile, Search, Settings.
* The capability-state component library (available / sample / gated / unverified / empty).
* Keyboard map and focus ring; reduced-motion switch.
* `platform`: app-data paths, single instance, open-in-browser.

**Deliverables:** an app that navigates every route and shows the right state for each, with no
data and no video.

**Exit criteria:** visual review of the gallery and all five capability states; keyboard-only
navigation reaches every control; no route shows a spinner for a gated capability.

---

## 4. Phase 2 — Read data plane (3 w)

**Scope**

* `web`: reqwest client, cookie jar (`ttwid`), host allow-list, size caps, WAF classifier,
  token buckets.
* `parser`: island extraction + typed scopes; HTML metadata; oEmbed; `textExtra`; `statsV2`
  string/number handling.
* `web` routes: `/foryou`, `/@handle`, `/oembed`, `/api/comment/list/`,
  `/api/comment/list/reply/`, `/api/search/suggest/guide/`.
* `store`: SQLite schema, migrations, item/author/comment repositories, raw-JSON retention,
  asset cache skeleton.
* `app`: FeedService (sample only), ProfileService (header only), CommentService (paged),
  SuggestService.
* `ui`: render the feed items as static cards (no pager yet), profile header, comment list.

**Deliverables:** the two real For You items, the real `@tiktok` header when available, the real
comment thread for one item, and trending suggestions — all from fixtures in CI and from the live
edge in a manual run.

**Exit criteria:** an offline test suite proves every parser; a manual anonymous run shows the
same data; a WAF hit produces the gated state, not a crash; no test opens a socket.

**Risks:** the edge is intermittent (E01/E03); the sample may rotate (Q5). The demo must be
reproducible from fixtures even when live is unavailable.

---

## 5. Phase 3 — Native playback (4 w)

**Scope**

* `media::container`: ISO-BMFF boxes, `moov/trak/stbl`, sample tables, `sidx/moof` tolerance,
  checked arithmetic, fuzz target.
* `media::decode`: `VideoBackend` trait, `openh264` backend, SPS/PPS, VUI colour, frame output.
* `media::fetch`: Range client, prefix strategy, resume, expiry refresh, allow-list.
* `media::scheduler`: bounded queue, audio clock, late-drop, seek.
* `media::audio`: AAC via `symphonia`, output via `cpal`/`rodio`, volume/mute, optional loudness
  normalisation.
* `media::surface`: `ColorImage` → texture, letterbox, 9:16 stage.
* `app::player`: item → variant selection (`bitrateInfo`), preload next, error states.
* ABR policy: format mp4, prefer h264, highest height within measured throughput ×2 headroom, cap
  1080p.

**Deliverables:** a real TikTok clip plays start-to-finish with audio; pause, seek, mute; poster
fallback; expired-URL refresh.

**Exit criteria** (from `NATIVE_MEDIA_ARCHITECTURE.md` §12): parse a recorded prefix; decode the
first GOP; 6 s playback at ≥ 30 fps with A/V drift < 50 ms; seek to 50 % in < 300 ms warm;
variant switch without a > 150 ms stall; survive URL expiry; < 300 MB RSS with 20 items cached.

**Risks:** CPU decode on weak hardware; audio clock drift; parser bugs. Mitigation: 540p cap,
fuzzing, poster fallback.

**Go/no-go gate 2:** if H.264 540p cannot hold 30 fps on the reference machine, re-open
`ADR-0013` (libmpv) before phase 4.

---

## 6. Phase 4 — Feed experience (3 w)

**Scope**

* Snap pager: one item per viewport, wheel/trackpad/keys, fling, rubber-band at ends, no double
  advance.
* Neighbour preload: poster + media prefix for the next two items; cancel on reversal.
* Action rail: avatar, like (state only, disabled write), comment, bookmark (local only), share,
  sound disc.
* Caption block: author, caption, `textExtra` links, hashtags, sound; clamp/expand.
* Hover/tap controls; inactivity fade; mute state; progress bar and scrub preview.
* History/resume (local, clearable); "sample only" end state when the 2 items are exhausted.
* Ambient tint from the current frame (64×64), glass optional.

**Deliverables:** the feed feels like a feed: scroll, snap, play, pause, open comments, share.

**Exit criteria:** `UI_VISUAL_DIRECTION.md` §13 items 1–3; 60 fps target on the reference machine
(or a documented 30 fps cap); no blank frame between items; no preload storm.

---

## 7. Phase 5 — Comments, search, profile (3 w)

**Scope**

* Comment drawer: paged list, two-level threads, lazy replies, stable scroll on expand, virtualised.
* Composer: visible but disabled with "Sign in on tiktok.com to comment" (no credential UI).
* Search: field, shortcut, suggestion dropdown (E17), keyboard navigation, result capability state.
* Profile: header, stats formatting, tabs, gated grid empty state, share.
* Video detail route: resolve from the item cache, deep-link grammar, back/forward.
* Explore/discover: category chips from SSR, gated item panels.

**Deliverables:** the full read surface of the product, with every gated action explained.

**Exit criteria:** opening comments does not drop video frames; deep links resolve or explain;
search never implies it has results when the route is gated.

---

## 8. Phase 6 — Polish and accessibility (3 w)

**Scope**

* Frosted glass: three-pass effect with tint fallback, runtime toggle, per-panel `Frost`.
* Motion system: tokenised durations, reduced-motion, like burst, drawer, snap.
* Captions: WebVTT fetch/parse, overlay, on/off, language choice.
* Settings: playback (fit, quality cap, volume), appearance (dark/light, accent, glass), privacy
  (history clear, cache clear), about (not affiliated, licences).
* Accessibility: labels, focus order, high contrast, large text, screen-reader pass.
* Text: CJK/emoji/RTL matrix, elision + tooltips.
* Error/empty states: every one reviewed against the capability copy deck.

**Deliverables:** a build that looks and feels finished for the implemented scope.

**Exit criteria:** `UI_VISUAL_DIRECTION.md` §13 items 4–7; a11y audit checklist; no layout shift
when glass is toggled; caption sync within 100 ms.

---

## 9. Phase 7 — Hardening and release readiness (4 w)

**Scope**

* Fuzzing: island, WebVTT, container; corpora from fixtures; CI smoke.
* Performance: frame time, memory ceiling, cold start, cache hit rates; document numbers.
* Security: close S14 (update signing or no auto-update), S15 (native provenance), review logs
  and redaction.
* Packaging: Windows/macOS/Linux installers, code signing, `THIRD_PARTY_NOTICES.md`, licence
  files, source offer if any LGPL component is added.
* Legal: consumer Terms fetched and quoted; counsel opinion; trademark/branding review; age gate.
* Distribution decision: private build vs public; app-store policy check.
* Documentation: user guide, limitations page, "what this client does not do".

**Deliverables:** release candidate + a limitations document that matches the capability matrix.

**Exit criteria:** all Critical/High security findings closed or accepted in writing; legal
sign-off; a blind-install test on a clean machine; no network calls except the allow-listed
TikTok hosts and the update endpoint (if any).

---

## 9A. Phase 8 — Authenticated mode (conditional, +4 w)

**This phase is not committed and is not part of the anonymous product.** It begins only after all
of its entry gates are met, and it may be cancelled at any point without affecting Phases 0–7.

**Entry gates**

1. `ADR-0015` and `ADR-0016` accepted by a human.
2. Counsel opinion recorded for the intended (private) use and for any distribution model.
3. Authorized test accounts with written consent.
4. p05 (handoff) and p06 (keyring) prototypes pass on the target platforms.

**Scope**

* `session`: snapshot schema, allow/deny cookie policy, fake store, keyring store with chunking and
  meta-last commit, sweep.
* `auth`: state machine, `LoginSurface`, `SessionProbe`, error taxonomy.
* `auth-webview`: child process, per-account profile, navigation/permission policy, cookie read,
  status protocol; compile-time feature, off by default.
* `app`: account registry, per-account client/jar/cache, epoch fencing, switching.
* `ui`: consent sheet, "Add account", account chip, honest states; **no credential widgets**.
* `platform`: keyring backends, process/job control, WebView runtime detection.

**Deliverables:** an opt-in build that signs in through TikTok's own page, stores the session in the
OS keyring, switches accounts without a restart, and keeps the capability map honest.

**Exit criteria:** `AUTHENTICATION_TEST_PLAN.md` AT1–AT9; zero-bleed and cleanup tests; no engine in
the default build; no attestation cookie captured; security review gates closed.

**Explicit non-goals:** writes, signing, WAF/CAPTCHA handling, whole-jar capture, remote logout by
cookie injection, a persistent browser profile, and any browser UI in the main window.

**Likely outcome if TikTok binds sessions to browser state:** the mode is withdrawn (`ADR-0015`
revisit trigger) rather than extended.

---

## 10. Dependency graph of the phases

```
P0 ──► P1 ──► P2 ──┬──► P4 ──► P5 ──► P6 ──► P7
        │          │                              ╲
        └──► P3 ───┘                               ╲ (conditional)
                                                    ╲► P8
```

* P3 (media) can start in parallel with P2 once P0's decoder spike passes.
* P4 needs both P2 (items) and P3 (frames).
* P5 needs P2 (comments/profile) and P4 (drawer host).
* P6 is cross-cutting but scheduled after the surfaces exist.
* P7 needs everything.
* P8 is optional, follows P7, and depends on acceptance of `ADR-0015`/`ADR-0016` rather than on
  product features.

---

## 11. What is **not** on this roadmap

| Excluded | Reason | Would require |
|---|---|---|
| Feed pagination | attestation (B2) | a new authorised capability + ADR |
| Search results | attestation (B2) | same |
| Profile grid | attestation (B2) | same |
| Likes, follows, comment posting | session + attestation (B2+B4) | `ADR-0014` authenticated mode + a new ADR |
| Following feed | session + follow graph | same |
| Notifications, DMs | session + attestation | same |
| LIVE | unverified; different media stack | a separate research phase |
| DRM content | anti-circumvention | not supported, by policy |
| Upload/create | out of product scope | a different product |
| WebView **as UI** / in-app browser | prohibited objective | a different product (the Phase 8 login surface is not a UI) |

These are outside the approved capability set until the boundary changes. The **only** conditional
future phase is Phase 8 (opt-in authentication); it does not remove the attestation boundary and it
does not make any row above available.

---

## 12. Verification harness

| Gate | What is run | Pass condition |
|---|---|---|
| G0 | Spikes + CI | all spikes measured; CI green |
| G1 | Fixture suite | every parser test passes offline |
| G2 | Manual anonymous run | feed/profile/comments/suggestions match fixtures |
| G3 | Media suite | `NATIVE_MEDIA_ARCHITECTURE.md` §12 |
| G4 | Feed soak | 30 min scrolling, no leak, no frame stall > 200 ms |
| G5 | a11y pass | keyboard-only + screen reader checklist |
| G6 | Security | no Critical/High open; fuzz smoke clean |
| G7 | Release | clean-machine install; legal sign-off; limitations doc |
| G8 | Auth (conditional) | `AUTHENTICATION_TEST_PLAN.md` AT1–AT9; zero-bleed; no engine in default build |

Each gate produces a short written report with numbers, not a checkbox.

---

## 13. Staffing and sequencing notes

* One engineer can execute P0–P2; P3 benefits from a second engineer (codec/container) in
  parallel.
* UI polish (P6) is the easiest to underestimate; the reference's quality is ~1.4 MB of custom
  painting, and this project writes its own.
* Legal review runs in parallel from P2 and must not be treated as a final checkbox.
* P8 is not schedulable by engineering alone: it needs ADR acceptance, counsel, and test accounts
  before the first line of code. Plan it as a separate decision, not as backlog.
* If only one engineer and a short timeline: ship P0–P4 as a **private prototype**, and defer P5–P7.
  That still proves the product thesis (real feed item + native playback + real comments).

---

## 14. Go/no-go summary

| Gate | Decision |
|---|---|
| After research package | approve architecture and boundary |
| After P0 | confirm renderer + media stack with measurements |
| After P3 | confirm 30/60 fps target on reference hardware |
| Before distribution | legal opinion + branding + limitations doc |
| Before P8 | ADR-0015/0016 accepted + counsel + authorized accounts + p05/p06 |
| Before auth distribution | separate legal sign-off; tests AT1–AT9 |

If any gate fails, the response is to amend the relevant ADR — not to cross the attestation
boundary.

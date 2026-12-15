# Final Research Report — V2.1

**Date:** 2026-12-14
**Status:** research complete (V2 + Section 7 authentication expansion); **no production code
written**; architecture proposed for human approval. Authenticated mode is **designed but not
approved**, opt-in, non-default, and legally gated.
**Product objective (fixed, not renegotiated by this report):** a standalone, native **Rust**
desktop client that reproduces the user-facing experience of **TikTok Web** — not a companion app,
not an API wrapper, not a WebView around tiktok.com. An isolated WebView may be spawned only for
interactive login and is destroyed after handoff.

**Evidence legend.** `[F]` observed fact with a locator · `[A]` analysis/inference from facts ·
`[H]` hypothesis, untested · `[U]` unverified · `[X]` external claim, not verified by us.
Evidence ids `E01`–`E35` are defined in `README.md` §2; every load-bearing claim below cites one.

---

## 1. The answer

> **Yes — a standalone native Rust client that reproduces a substantial, honest part of TikTok Web
> is technically feasible today, without a browser engine as its UI, without the official Developer
> API, and without crossing the attestation boundary. No investigated feature is technically
> impossible. The remaining gap is concentrated in one access-control mechanism (request
> attestation) plus authentication for writes, and in legal review — not in client engineering.
> A real web session can be acquired through an isolated, disposable WebView (Section 7), but it
> does not remove the attestation gate, and the consumer Terms make authenticated distribution
> legally adverse.**

The evidence is not a projection. In one anonymous session the client obtained, with plain HTTP
and no signing:

* the **For You sample**: two complete item objects with video, author, music, stats, captions and
  four media variants (E02/E20), stable across four requests (E26);
* a **complete profile object** with 39 user fields and stats (E03);
* **comment threads** (`total: 2424`, cursor paging) and **replies** (E15/E16);
* **search suggestions** (E17);
* **oEmbed** metadata (E06);
* **range-addressable MP4 bytes**, `206`, `video/mp4`, `ftyp isom … avc1` (E19).

What it did **not** obtain: feed pagination, search results, profile video grids, item-detail JSON
for arbitrary ids, or any write action. Those routes return an empty body or `400` (E18), and the
edge intermittently serves a WAF challenge instead of a page (E01). That is an **access-control
boundary**, and this project stops at it by policy (`ADR-0011`).

---

## 2. The six-way classification

The mission requires six distinct categories, and they must not be collapsed into "works / doesn't
work".

### 2.1 Implementable now — verified end-to-end

These are exactly the eight `FEASIBLE` rows of `TECHNICAL_FEASIBILITY_MATRIX.md`, grouped, plus the
WAF classifier that every read depends on. Verified-but-constrained capabilities are in §2.2, not
here.

| Capability | Evidence | Notes |
|---|---|---|
| App shell and navigation (routes, back/forward, deep links) | E02–E05 | every observed page shell is reachable; some are challenged |
| For You **sample** (2 items) | E02/E26 | real items, real media URLs, real metadata |
| Native video playback at the H.264 variant | E19/E20 | 540p, progressive MP4, Range |
| Comments (paged) | E15 | 5/page, cursor, `has_more` |
| Replies (two levels) | E16 | `reply_id` / `reply_to_reply_id` |
| Sharing: canonical link and system share | E02/E20 | uses the item's `share_url`; no media URL copied |
| Anonymous session (`ttwid`) | E14 | no account needed |
| oEmbed previews | E06 | `application/json`, 542 B |
| WAF detection and honest degradation | E01 | required for every read surface; not a matrix row |

### 2.2 Technically verified, but constrained in coverage

| Capability | Evidence | Constraint | Status |
|---|---|---|---|
| Profile metadata (user, stats, bio, avatars) | E03 | served once, then challenged (B5) | FEASIBLE WITH LIMITATIONS |
| Search suggestions | E17 | keyword appears ignored → label as trending | FEASIBLE WITH LIMITATIONS |
| Video details | E02/E20 | only for items already seen in a sample | FEASIBLE WITH LIMITATIONS |
| Captions | E20 | only where the item offers a WebVTT URL; fetch untested | FEASIBLE WITH LIMITATIONS |

### 2.3 Needs further investigation (no blocker demonstrated)

| Question | Why open | Would change |
|---|---|---|
| Is there an unsigned item-detail route? (`reflow`, `clips`) | candidates in bundles, not probed (R26/R27) | deep links resolve natively |
| Is there a per-query suggestion route? | `guide` ignores `keyword` (E17) | real autocomplete |
| Why is profile `itemList` empty? | E03 shows `[]` for a 1,526-video account | profile grid for some users |
| Can the SSR sample exceed 2 items? | `seo.abtest count: 50` exists (E07) | a longer native feed |
| Does the sample rotate by region/day/bucket? | stable for 4 requests (E26) | cache TTL |
| LIVE | endpoints/chunks exist; never requested (Q9) | a separate media stack |
| DRM signalling | ExpressPlay in CSP; no DRM item seen (Q10) | refusal UX |
| Real 1080p frame cost | host GPU not representative (Q11) | 30 vs 60 fps, backend |

### 2.4 Access-control-limited (the boundary)

| Capability | Mechanism | Observed |
|---|---|---|
| Feed pagination / personalisation | attestation B2 | `{"status_code":0}` (E18) |
| Following feed | attestation + session B2+B4 | `400` (E18) |
| Search results | B2 | 0 B (E18) |
| Profile video grid | B2 | `itemList: []` (E03) |
| Item detail for arbitrary ids | B2 | 0 B (E18) |
| Music/hashtag item lists | B2 | 0 B (E18) |
| Likes, follows, comment posting, DM share | B2 + B4 | bundle routes only (E13); local-only bookmarking is separate and feasible |
| Notifications | B2 + B4 | `400` (E18) |
| Direct messages | B2 + B4 | routes known |
| Signed-in session | B4 | no authorization path used; Section 7 designs an isolated-WebView handoff, unverified end-to-end |

**No attempt was made to satisfy any of these.** The barrier inventory, including the WAF (B1),
signing (B2), CAPTCHA (B3), account (B4), edge intermittency (B5), DRM (B6), and legal (B7), is in
`ACCESS_CONTROL_AND_LIMITATIONS.md`.

### 2.5 Legal review required

| Area | Status | Why |
|---|---|---|
| Public HTML/JSON reads by a native client | **ADVERSE (text) / counsel required** | consumer Terms fetched (E27): §5 prohibits incorporating the Services into another program and automated access; reading is not thereby "permitted" |
| Undocumented `/api/…` reads | **ADVERSE / higher risk** | no explicit permission; "it answered" is not a licence |
| Media playback and local caching | **LEGALLY UNCLEAR** | copyright/communication rights separate from access; §7A conditions display on written consent |
| Isolated-WebView login for the user's own account | **UNCLEAR → ADVERSE** | the login act resembles browser use; the surrounding native client is what §5 targets |
| Storing a web session / multi-account | **HIGH RISK** | a password-equivalent secret; privacy obligations; still unauthorised by the Terms |
| Redistribution / re-hosting | **HIGH RISK** | not done, and out of scope |
| Distribution, branding, trademark | **REVIEW REQUIRED** | no TikTok mark/logo; "not affiliated" notice |
| DRM circumvention | **PROHIBITED BY LAW** (most jurisdictions) | refused by design |

This column does **not** decide technical feasibility. It decides whether a build may be
distributed, and to whom (`LEGAL_AND_COMPLIANCE.md` §12–§17).

### 2.6 Genuinely impossible

* **Technically impossible within the viewer scope: none found.** Every mainstream surface is
  either open, gated, or unverified; none is demonstrated impossible.
* **Legally impossible: DRM circumvention.** Decrypting licence-protected content is prohibited by
  anti-circumvention law in most jurisdictions; the client refuses.
* **Impossible under the project's rules: satisfying the attestation boundary.** This is a
  self-imposed hard stop (`ADR-0011`), not a claim about the world. Removing the rule would not
  make the act lawful or wise; it would make the project a bypass tool.

> **No scope downgrade.** This report does not redefine the objective as "companion". It says the
> full web-equivalent client is the objective, that a large verified subset is buildable now, and
> that the remainder is behind a documented boundary that the project will not cross.

---

## 3. Feature verdict table (25 rows)

From `TECHNICAL_FEASIBILITY_MATRIX.md`; reproduced here for the decision.

| # | Feature | Verdict | Verified |
|---|---|---|---|
| 1a | For You — anonymous sample | **FEASIBLE** | yes |
| 1b | For You — paginated/personalised | **ACCESS-CONTROLLED** | gate observed |
| 2 | Following feed | **ACCESS-CONTROLLED** | `400` |
| 3 | Search results | **ACCESS-CONTROLLED** | 0 B |
| 4 | Search suggestions | **FEASIBLE WITH LIMITATIONS** | yes |
| 5 | User profiles | **FEASIBLE WITH LIMITATIONS** | yes, intermittent |
| 6 | Video playback | **FEASIBLE** | yes |
| 7 | Comments | **FEASIBLE** | yes |
| 8 | Replies | **FEASIBLE** | yes |
| 9 | Likes | **ACCESS-CONTROLLED** | route only |
| 10 | Follow | **ACCESS-CONTROLLED** | route only |
| 11a | Sharing — link/oEmbed/system | **FEASIBLE** | yes |
| 11b | Sharing — in-app DM | **ACCESS-CONTROLLED** | route only |
| 12 | Navigation/routing | **FEASIBLE** | yes |
| 13a | Session — anonymous | **FEASIBLE** | yes |
| 13b | Session — signed-in | **ACCESS-CONTROLLED** | no path used |
| 14 | Video details | **FEASIBLE WITH LIMITATIONS** | sample only |
| 15 | Captions | **FEASIBLE WITH LIMITATIONS** | URLs present |
| 16 | oEmbed previews | **FEASIBLE** | yes |
| 17 | Collections/playlists | **ACCESS-CONTROLLED** | — |
| 18 | Notifications | **ACCESS-CONTROLLED** | `400` |
| 19 | Direct messages | **ACCESS-CONTROLLED** | — |
| 20 | LIVE | **UNVERIFIED** | not probed |
| 21 | Premium/DRM | **UNVERIFIED** (legally refused) | CSP only |
| 22 | Account security/passkeys | **ACCESS-CONTROLLED** | — |

**Roll-up:** FEASIBLE **8** · FWL **4** · ACCESS-CONTROLLED **11** · UNVERIFIED **2** ·
**BLOCKED 0**.

### 3A. Authentication and multi-account verdicts (Section 7)

Added 2026-12-14. These rows do not replace the 25 above; they classify the authentication
surfaces separately because their constraints are different.

| # | Capability | Verdict | Evidence / constraint |
|---|---|---|---|
| A1 | Official OAuth (Desktop Login Kit) | **FEASIBLE WITH LIMITATIONS** | loopback + PKCE verified (p01); token exchange needs `client_secret` → broker; scopes do not cover web feed |
| A2 | Isolated-WebView web-session login | **FEASIBLE WITH LIMITATIONS** | platform cookie APIs verified (E31–E34); child-process pattern (E23); end-to-end unverified; legal adverse (E27) |
| A3 | Password / e-mail / phone login inside WebView | **UNVERIFIED** | offered on web (E11); desktop WebView completion untested |
| A4 | QR login inside WebView | **UNVERIFIED** | `qrcode-react` chunk + i18n (E11); mechanism standard, untested |
| A5 | Passkey / WebAuthn login | **UNVERIFIED** | chunks (E11); support page is mobile-framed (E29); desktop-web availability doubtful |
| A6 | Third-party provider login (Google/Apple/Facebook/LINE/Kakao) | **CONDITIONAL / BLOCKED IN WEBVIEW (Google)** | Google returns `disallowed_useragent` (E30); system-browser login cannot hand off |
| A7 | 2SV and CAPTCHA completion | **FEASIBLE WITH LIMITATIONS (user-driven)** | user completes in TikTok's page (E29); app must not interact |
| A8 | Session capture with identity-only policy | **FEASIBLE WITH LIMITATIONS** | HttpOnly readable by host (E31–E34); attestation artefacts excluded by policy (`ADR-0015`) |
| A9 | Session persistence across restarts | **UNVERIFIED** | cookies are HTTP state `[A]`; server acceptance/binding not tested |
| A10 | Multi-account switching and isolation | **FEASIBLE WITH LIMITATIONS** | standard per-account isolation (`ADR-0016`); zero-bleed tests pending |
| A11 | Authenticated writes (like/follow/comment) | **ACCESS-CONTROLLED** | still needs attestation + CSRF (E18) |
| A12 | Authenticated feed pagination / search | **ACCESS-CONTROLLED** | attestation is independent of the session (E18) |

**Auth roll-up:** FWL **5** (A1, A2, A7, A8, A10) · UNVERIFIED **4** (A3, A4, A5, A9) ·
CONDITIONAL **1** (A6) · ACCESS-CONTROLLED **2** (A11, A12) · **BLOCKED 0**.

**The Q12 answer, plainly:** login and multi-account session handling are **mechanically
implementable** — a real browser engine can perform TikTok's own sign-in, the host can read the
resulting HttpOnly cookies on all three platforms, and the session can be stored in the OS keyring
and used by a native HTTP client. What is **not** established is that TikTok will accept a native
client holding that session, that any gated surface unlocks, that every login method works inside a
WebView, or that distribution is lawful. The design therefore exists, is gated, and is not the
default.

---

## 4. Why V1 reached the opposite conclusion

`PREVIOUS_RESEARCH_CRITIQUE.md` records this in full; the short version is three premises, each
falsified by V2 evidence.

| V1 premise | Why it was wrong | V2 evidence |
|---|---|---|
| "The official Developer API is the data plane." | It measures vendor permission, not what the web does. The client is not a Developer-API client. | E02/E03/E15–E17 |
| "The web is closed: `/` returned a WAF challenge." | The challenge is route- and rate-sensitive, not absolute; `/foryou` served 4/4. V1 treated one challenged request as a property of the whole site. | E01/E02 |
| "No media URL in the API ⇒ no native playback." | The web item object contains `playAddr`/`bitrateInfo` and the CDN serves 206 MP4. | E19/E20 |

Two secondary errors:

* **Observation vs assumption.** V1 wrote "impossible" where it had "not observed working".
  `TECHNICAL_FEASIBILITY_MATRIX.md` now separates the two and requires evidence for BLOCKED.
* **Missing API vs impossible.** V1 let the 35-row official-API matrix decide the product. That
  matrix remains correct about the vendor surface (`TIKTOK_OFFICIAL_API.md`) and is no longer used
  as the feasibility answer (`API_CAPABILITY_MATRIX.md`).

**What V1 got right and V2 keeps:** the legal clause analysis, the prohibition on credential
collection and bypass, the p01–p04 measurements, the media-engine comparison, and the conclusion
that a distributed product needs a real legal position. V1's engineering work is valid; its
framing and its BLOCKED verdicts are not.

---

## 5. Architecture in one page

```
┌──────────────────────────── egui shell (UI thread) ────────────────────────────┐
│ nav rail · top search · 9:16 stage · action rail · comment drawer · states      │
└───────────────▲───────────────────────────────────────────────┬────────────────┘
                │ typed events                                  │ typed commands
┌───────────────┴───────────────────────────────────────────────▼────────────────┐
│ app: FeedService · ProfileService · CommentService · SuggestService · Player    │
│      capability map (Available / Limited / AccessControlled / Unverified)      │
└───────┬──────────────────┬──────────────────┬──────────────────┬───────────────┘
        │                  │                  │                  │
   ┌────▼────┐        ┌────▼────┐        ┌────▼─────┐       ┌────▼─────┐
   │ web     │        │ parser  │        │ store    │       │ media    │
   │ reqwest │        │ island  │        │ SQLite   │       │ H.264 +  │
   │ WAF     │        │ HTML    │        │ assets   │       │ Range +  │
   │ classify│        │ WebVTT  │        │ raw JSON │       │ clock    │
   └─────────┘        └─────────┘        └──────────┘       └──────────┘
```

* **Data plane:** HTML-first (`ADR-0012`) — SSR island, unsigned reads, CDN media, oEmbed.
* **Attestation:** unavailable capability, hard stop (`ADR-0011`).
* **Media:** `openh264` + software conversion + egui texture; `libmpv` optional later
  (`ADR-0013`).
* **Session:** anonymous by default (`ADR-0014`); an opt-in, feature-gated isolated-WebView
  handoff is designed in `ADR-0015`/`ADR-0016` and is not part of the default build.
* **Auth process:** a disposable child-process WebView, identity-only cookie capture, OS keyring;
  no engine after handoff.
* **UI:** egui/glow with a ytm-rs-inspired design language, clean-room
  (`ADR_0002_YTM_RS_UI_REUSE.md`).
* **Storage:** SQLite for records, content-hashed files for assets.

Full detail: `RUST_CLIENT_ARCHITECTURE.md`; media: `NATIVE_MEDIA_ARCHITECTURE.md`; UI:
`UI_VISUAL_DIRECTION.md`.

---

## 6. What the user will actually see

A first-run, anonymous build would show:

1. **For You**: two real videos, playable natively, with real author/caption/music/stats, a real
   action rail and a "sample only" marker. Scrolling past the second item shows an honest end
   state.
2. **Comments**: the real thread for either item, paged, with replies expandable; a composer that
   explains that posting needs a signed-in web session.
3. **Search**: real trending/default suggestions; a results area that explains the gate.
4. **Profile**: a real header for a profile that is currently served; a grid area that explains
   the gate.
5. **Share**: copy canonical link, system share, oEmbed preview.
6. **Settings**: playback, appearance, history/cache, about, limitations.

It would **not** show a Following feed, search results, a profile grid, likes/follows, DMs,
notifications, or LIVE. Those are visibly unavailable, with a reason — not broken.

**If the opt-in authenticated build is enabled** (and only after every `ADR-0015` gate), the
differences are: an account menu with "Add account", a consent sheet, an isolated TikTok sign-in
window, and an account chip with honest states (`signed in`, `limited verification`, `verification
needed`, `session expired`). The main window still contains no credential field and no embedded
TikTok page. Gated surfaces may remain gated; the capability map says so before the user clicks.

**This is not a downgraded objective.** It is the maximum honest surface of the objective under
the boundary. Every gated surface has a named barrier and a documented path to revisit.

---

## 7. Risk register

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Edge changes and parsers break | High | High | tolerant parsing, fixtures, raw-JSON retention, capability fallback |
| WAF increasingly challenges reads | Medium | High | cache last good content; honest states; no evasion |
| Native H.264 540p is not smooth on low-end hardware | Medium | High | measure in phase 0; worker-thread conversion; resolution cap; libmpv escape hatch |
| Legal review concludes public-web reads are unacceptable | Medium | **Existential (distribution)** | decide before public release; private prototype only until then |
| Scope pressure to cross the attestation boundary | High | **Existential (project integrity)** | `ADR-0011`, CI greps, test that pins the capability map |
| UI quality gap vs a mature client | Medium | Medium | tokens first, reference-informed design, acceptance tests |
| Decoder/parser memory-safety bug | Medium | High | fuzzing, caps, dependency updates, process isolation later |
| Trademark/branding mistake | Medium | High | own mark, "not affiliated", counsel review |
| Maintenance burden of an undocumented surface | High | Medium | isolate in `web`/`parser`, versioned fixtures, no assumptions in `core` |
| Session theft (auth build) | Medium | **Critical** | keyring only, disposable profile, active-account-only decryption, redaction tests |
| Cross-account bleed | Medium | **Critical** | per-account jar/client/cache/keyring, epoch fencing, zero-bleed tests |
| Repeated 2SV / account lockout | High | Medium | one login at a time, no auto-retry, attempt cap, honest copy |
| Captured session rejected by TikTok | Medium | Medium | probe and degrade to anonymous; do not invent a refresh flow |
| Attestation capture creeps into the allow-list | Medium | **Existential (project integrity)** | deny-list CI invariant, policy tests, ADR review |
| Third-party provider blocks WebView | High (Google) | Low | detect, explain, offer password/QR; never work around |
| Consumer Terms enforcement | Medium | **Existential (distribution)** | legal sign-off before any distro; private prototype only |

---

## 8. Decisions requested

1. **Approve the architecture** in `RUST_CLIENT_ARCHITECTURE.md` and the boundary policies
   (`ADR-0011`–`ADR-0014`, `ADR_0002_YTM_RS_UI_REUSE.md`).
2. **Approve Phase 0 only** (`IMPLEMENTATION_ROADMAP.md` §2): workspace, CI, capability map, and
   five measured spikes. No feature work before the spikes report.
3. **Confirm the product remains the full TikTok-Web objective**, with gated surfaces represented
   honestly rather than removed from the mission.
4. **Commission legal review** (consumer Terms, media, distribution, branding) in parallel; do not
   approve public distribution on the strength of this report.
5. **Confirm the stop line**: no attestation implementation, no WAF/CAPTCHA solving, no credential
   collection, no whole-jar cookie harvest. If that line is unacceptable, the correct decision is to
   stop the project, not to move the line.
6. **Approve `ADR-0015`/`ADR-0016` for research only** — not for implementation yet: the opt-in
   isolated-WebView login and multi-account isolation design, with identity-only capture and the
   attestation deny-list.
7. **Commission legal review of the authenticated mode separately** from the anonymous build,
   including the consumer Terms (§5, §7A), session storage as personal data, and distribution.
8. **Authorise test accounts and a private test campaign** before any auth code is merged; no real
   user accounts, no live credentials, and the test plan's stop conditions apply.

---

## 9. Confidence and falsifiability

| Claim | Confidence | Basis |
|---|---|---|
| Open reads work anonymously | **High** | repeated live observations, saved fixtures |
| Gated routes are gated by attestation | **High** for the observation; **Medium** for the single-mechanism explanation | empty/400 responses + bundle/signing evidence |
| Native H.264 playback is feasible | **High** technically; **Medium** for 60 fps on weak hardware | byte-level verification + p03; no live decode on this host |
| Profile metadata is intermittent | **High** | 1 success / 3 challenges |
| Suggestions are not query-specific | **Medium** | two keywords, near-identical lists |
| Legal position (anonymous build) | **Low / adverse** | consumer Terms now quoted (E27); counsel required |
| WebView cookie handoff mechanism | **High** | vendor APIs (E31–E34) + reference precedent (E23) |
| TikTok accepts a captured session natively | **Low–Medium** | `[H]`; no account test |
| Auth mode is distributable | **Low / adverse** | E27; legal gate |
| LIVE / DRM | **Unverified** | no probes |

**What would falsify this report:** evidence that the open reads require a signature we did not
send (they returned data), that the MP4 bytes are not decodable H.264 (they have an `avc1` sample
entry), or that the legal position is clearly prohibited (not yet established either way).

---

## 10. Deliverable index

| Document | Role |
|---|---|
| `README.md` | index + evidence ids E01–E35 |
| `PREVIOUS_RESEARCH_CRITIQUE.md` | V1 falsification record |
| `TIKTOK_WEB_ARCHITECTURE.md` | how the web app is built |
| `TIKTOK_NETWORK_INTERFACES.md` | 203 routes, verified shapes |
| `BROWSER_COMPATIBILITY.md` | required vs unnecessary browser behaviour |
| `AUTHENTICATION_AND_SESSION.md` | identity layers, anonymous session |
| `AUTHENTICATION_ARCHITECTURE.md` | V2.1 OAuth vs web-session overview and constraints |
| `TIKTOK_AUTHENTICATION_DEEP_DIVE.md` | login methods, cookie inventory, verified vs unverified |
| `LOGIN_FLOW_ARCHITECTURE.md` | child process, state machine, platform matrix, landing |
| `SESSION_MANAGEMENT_DESIGN.md` | snapshot, policy, keyring, switching, cleanup |
| `RUST_AUTH_IMPLEMENTATION.md` | crates, traits, protocol, CI invariants, stages |
| `AUTHENTICATION_SECURITY_REVIEW.md` | A1–A32 threat model and gates |
| `AUTHENTICATION_TEST_PLAN.md` | test matrix; account tests not executed |
| `ACCESS_CONTROL_AND_LIMITATIONS.md` | B1–B7, stop line |
| `TECHNICAL_FEASIBILITY_MATRIX.md` | 25-row verdicts + auth appendix |
| `API_CAPABILITY_MATRIX.md` | 41-interface matrix + session interfaces |
| `VIDEO_DELIVERY_RESEARCH.md` | MP4/Range, variants, URL anatomy |
| `NATIVE_MEDIA_ARCHITECTURE.md` | decode/render pipeline |
| `RUST_CLIENT_ARCHITECTURE.md` | workspace, modules, data flow |
| `YTM_RS_ARCHITECTURE_AUDIT.md` | reference architecture audit |
| `YTM_RS_UI_AUDIT.md` | reference visual mechanics |
| `YTM_RS_REUSE_FEASIBILITY.md` | reuse classes + licence |
| `UI_REUSE_FEASIBILITY.md` | surface-by-surface reuse |
| `UI_VISUAL_DIRECTION.md` | visual target and specs |
| `LEGAL_AND_COMPLIANCE.md` | legal analysis (V1 + V2 + V2.1 auth addendum) |
| `SECURITY_RESEARCH.md` | threat model, no-bypass policy, session-handoff threats |
| `IMPLEMENTATION_ROADMAP.md` | phases and gates; conditional auth phase |
| `OPEN_QUESTIONS.md` | Q1–Q40 and how to close them |
| `FINAL_RESEARCH_REPORT.md` | this document |
| `decisions/ADR_0002_YTM_RS_UI_REUSE.md` | requested UI-reuse decision |
| `decisions/ADR-0011-attestation-boundary.md` | hard stop |
| `decisions/ADR-0012-html-first-data-plane.md` | data plane |
| `decisions/ADR-0013-media-backend-strategy.md` | media stack |
| `decisions/ADR-0014-anonymous-first-session.md` | session policy (amended by ADR-0015) |
| `decisions/ADR-0015-isolated-webview-session-handoff.md` | opt-in login handoff |
| `decisions/ADR-0016-multi-account-session-storage.md` | multi-account isolation |
| `prototypes/p05_webview_cookie_handoff/README.md` | planned handoff prototype |
| `prototypes/p06_multi_account_keyring/README.md` | planned keyring prototype |

Legacy V1 documents remain in place and are audited, not deleted.

---

## 11. One-paragraph conclusion

TikTok Web is a server-rendered React application behind an intermittent WAF, whose pages carry a
hydration island and whose data plane is a large set of `/api/…` routes normally signed by a
separate VM. A native Rust client can reproduce the open part of that product today — a real
sample feed, real profiles, real comments and replies, real suggestions, real sharing, and real
H.264 playback — using ordinary HTTP, a defensive parser, SQLite, and a native media pipeline. The
closed part is one boundary, not a hundred: request attestation and the session that writes
require. This project represents that boundary as a type, refuses to cross it, and builds
everything else. That is a feasible product, an honest one, and a defensible one — provided the
legal question is answered separately and the scope is not quietly reduced to a companion.
Section 7 does not change that conclusion: it adds an opt-in, disposable-WebView login and
multi-account session design, explicitly excludes attestation state, and leaves the shipping
default anonymous until a human, a lawyer, and an authorized-account test all say otherwise.

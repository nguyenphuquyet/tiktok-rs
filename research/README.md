# TikTok-RS Research Package — V2.1

**Product objective (unchanged, and not negotiable in this package):** a standalone, native
**Rust** desktop client that reproduces the user-facing experience of **TikTok Web** without
embedding TikTok Web as its UI, without keeping a browser engine alive, and without being limited
to the official Developer APIs. An isolated WebView may be spawned **on demand, only for interactive
login/verification**, and destroyed immediately after session handoff (`ADR-0015`).

This directory contains the V2 investigation plus the V2.1 authentication expansion (mission
Section 7). V2 supersedes the V1 framing ("creator companion") and re-verifies every V1 conclusion
against new observations.

* Investigation window: **2026-12-14** (UTC).
* Method: source-first — ytm-rs source, TikTok public web surfaces, public static bundles,
  public documentation, platform vendor documentation, external public research. No account, no
  login attempt, no session, no signing code, no WAF/CAPTCHA interaction, no access-control
  circumvention.
* Every claim carries an evidence id (`E01`–`E35`), a date, and a confidence marker.
* Confidence markers: **[F]** observed fact · **[A]** analysis/inference from facts ·
  **[H]** hypothesis, untested · **[U]** unverified · **[X]** external claim, not verified by us.

**Package status:** V2.1 complete as of 2026-12-14. The 28-document reading order below, the seven
V2/V2.1 ADRs, and six prototype records are written; **no production code exists**. **Verdict:**
no investigated feature is technically impossible; the gap is one attestation boundary plus
authentication for writes, and legal review is a separate, unresolved column. Authenticated mode is
**designed, opt-in, non-default, and not approved for distribution**.

---

## 1. Read in this order

| # | Document | What it answers |
|---|---|---|
| 1 | `PREVIOUS_RESEARCH_CRITIQUE.md` | What V1 got right, what it got wrong, and which V1 "BLOCKED" verdicts are now falsified |
| 2 | `TIKTOK_WEB_ARCHITECTURE.md` | How TikTok Web is actually built (SSR gateway, hydration, chunks, WAF) |
| 3 | `TIKTOK_NETWORK_INTERFACES.md` | The 203 observed API routes and what is reachable |
| 4 | `BROWSER_COMPATIBILITY.md` | Which browser behaviours a native client must reproduce, and which it need not |
| 5 | `AUTHENTICATION_AND_SESSION.md` | Anonymous `ttwid` identity vs. real accounts; CSRF; session lifecycle |
| 6 | `AUTHENTICATION_ARCHITECTURE.md` | V2.1 overview: official OAuth vs isolated-WebView web session, and the rules that govern both |
| 7 | `TIKTOK_AUTHENTICATION_DEEP_DIVE.md` | Login methods, cookie inventory, what is verified vs not, provider constraints |
| 8 | `LOGIN_FLOW_ARCHITECTURE.md` | Child-process flow, state machine, platform matrix, landing detection, cancellation |
| 9 | `SESSION_MANAGEMENT_DESIGN.md` | Snapshot schema, cookie allow/deny policy, keyring store, switching, cleanup |
| 10 | `RUST_AUTH_IMPLEMENTATION.md` | Crates, traits, child protocol, pseudocode, CI invariants, staged plan |
| 11 | `AUTHENTICATION_SECURITY_REVIEW.md` | Threat model A1–A32, WebView hardening, privacy, release gates |
| 12 | `AUTHENTICATION_TEST_PLAN.md` | Mechanism, login, multi-account, security test matrix; all account tests NOT EXECUTED |
| 13 | `ACCESS_CONTROL_AND_LIMITATIONS.md` | The WAF, signing layer, CAPTCHA providers, and what they block |
| 14 | `TECHNICAL_FEASIBILITY_MATRIX.md` | Feature-by-feature feasibility, separated from API availability and legality |
| 15 | `API_CAPABILITY_MATRIX.md` | Capability matrix at the interface level (rewritten for V2) |
| 16 | `VIDEO_DELIVERY_RESEARCH.md` | Exactly how video bytes are delivered and fetched |
| 17 | `NATIVE_MEDIA_ARCHITECTURE.md` | How a native Rust client decodes and presents them |
| 18 | `RUST_CLIENT_ARCHITECTURE.md` | Proposed workspace, modules, data flow |
| 19 | `YTM_RS_ARCHITECTURE_AUDIT.md` | ytm-rs architecture, audited from source |
| 20 | `YTM_RS_UI_AUDIT.md` | ytm-rs visual/UI mechanics, audited from source |
| 21 | `YTM_RS_REUSE_FEASIBILITY.md` | What may be reused, and under what licence |
| 22 | `UI_REUSE_FEASIBILITY.md` | Reuse classification for a TikTok-shaped UI |
| 23 | `UI_VISUAL_DIRECTION.md` | The visual direction: ytm-rs glass, TikTok video-first |
| 24 | `LEGAL_AND_COMPLIANCE.md` | Legal assessment, kept separate from engineering; §18–§21 cover authentication |
| 25 | `SECURITY_RESEARCH.md` | Threat model, secret handling, redaction, no-bypass policy |
| 26 | `IMPLEMENTATION_ROADMAP.md` | Staged plan with verification criteria; conditional auth phase |
| 27 | `OPEN_QUESTIONS.md` | What is still unknown (Q1–Q40), and how to close it |
| 28 | `FINAL_RESEARCH_REPORT.md` | The answer to the success question |

ADRs: `decisions/ADR_0002_YTM_RS_UI_REUSE.md` (requested name), plus V2 decisions:
`ADR-0011-attestation-boundary.md`, `ADR-0012-html-first-data-plane.md`,
`ADR-0013-media-backend-strategy.md`, `ADR-0014-anonymous-first-session.md`, and V2.1:
`ADR-0015-isolated-webview-session-handoff.md`, `ADR-0016-multi-account-session-storage.md`.
The V1 ADRs `ADR-0001` (Slint) and `ADR-0005` (libmpv) are superseded by the V2 decisions above;
they remain in place as history.

Legacy V1 documents remain in place and are **not deleted**: they are the input that
`PREVIOUS_RESEARCH_CRITIQUE.md` audits. Where a V1 document conflicts with a V2 document, V2
wins and the conflict is recorded in the critique.

---

## 2. Evidence index

All raw captures are in `research/fixtures/web/`. Dates are 2026-12-14 UTC unless stated.

| Id | Evidence | File / locator | Conf. |
|---|---|---|---|
| E01 | WAF challenge stub: HTTP `200`, **1,462 bytes**, `SlardarWAF`, `#wci`, `#cs`, `#rci`, `#rs`, `#place_hold`, `dd9808.js`; returned for `/`, `/@tiktok/video/<id>`, `/@tiktok?lang=en`, `/@zzzz_no_such_user_9f3a2`, and (later) `/@tiktok` | `fixtures/web/root_browser.body.txt`, `video_detail.body.txt`, `profile_query.body.txt`, `profile_nonexist.body.txt`, `observations.json` | F |
| E02 | `/foryou` full SSR: HTTP `200`, **457,394–460,693 B**, 4/4 requests | `fixtures/web/foryou.body.txt`, `foryou_repeat_ids.json` | F |
| E03 | `/@tiktok` full SSR **once**: `414,891 B` with `webapp.user-detail` (user object, `stats`, `statsV2`, `itemList: []`) | `fixtures/web/profile_tiktok.body.txt`, `profile_user-detail.json` | F |
| E04 | Other SSR routes with **no data scopes**: `/explore` 407,071 B; `/search?q=cat` 398,232 B; `/tag/cat` 403,491 B; `/discover` 401,387 B; `/music/original-sound-…` 403,615 B | `fixtures/web/*.body.txt` | F |
| E05 | `/player/v1/<id>` embed shell: 38,794 B, no media data | `fixtures/web/player_v1.body.txt` | F |
| E06 | `oEmbed` returns `application/json`, 542 B, iframe HTML | `fixtures/web/oembed.body.txt` | F |
| E07 | Hydration island `__UNIVERSAL_DATA_FOR_REHYDRATION__` → `__DEFAULT_SCOPE__` → named scopes | `foryou_island.json`, `profile_user-detail.json` | F |
| E08 | `webapp.app-context`: `csrfToken`, `wid`, `odinId`, `encryptedWebid`, `abTestVersion` (556 params), `nonce`, `requestId`, `host` | `foryou_island.json` | F |
| E09 | `webapp.biz-context`: domain map (`rootApi`, `imApi`, `webcastApi`, …), `bitrateConfig`, `xgplayerInitHost`, `upliftModelInfo`, `videoOrder` | `foryou_island.json` | F |
| E10 | `webapp.i18n-translation`: 2,513 UI strings | `foryou_island.json` | F |
| E11 | `chunk-manifest`: **169** lazy chunks, incl. `captcha-ie/-in/-no1a/-sg/-ttp/-ttp2/-useastred/-va`, `login-button`, `qrcode-react`, `passkey-popup-side-effect-island`, `multi-account-controller`, `comment-sidebar`, `immersive-player` | `foryou.body.txt` | F |
| E12 | ~60 `<script>` per page; main bundle **559,786 B**; `webmssdk.js` **247,930 B**; signing absent from app bundles | `bundle_webapp-desktop.js`, `bundles/webmssdk.js` | F |
| E13 | **203** distinct `/api/…` paths extracted from public bundles | `bundles/*`, scan script output | F |
| E14 | Anonymous session: `ttwid` (127 chars), `tt_csrf_token`, `tt_chain_token`; Akamai + `TLB` + `Goofy Node` + `x-gw-dst-psm: serverless.tiktok.desktop` | `foryou_headers.json` | F |
| E15 | `GET /api/comment/list/` unsigned, **with and without cookies**: 5 comments/page, `total: 2424`, `has_more`, `reply_comment_total`, `thread_id`, full user objects | `fixtures/web/api/comment_list_*.json` | F |
| E16 | `GET /api/comment/list/reply/` unsigned: 5 replies with `reply_id`, `reply_to_reply_id` | `api/comment_reply.json` | F |
| E17 | `GET /api/search/suggest/guide/`: 10 `{word, group_id}` items; `keyword` appears **ignored** (`cat` and `travel` return near-identical lists) | `api/suggest_*.json` | F |
| E18 | Empty/refused: `item/detail/` 0 B; `user/detail/` 0 B; `recommend/item_list/` `{"status_code":0}`; `search/general/full/` 0 B; `post/item_list/` 0 B; `music`/`challenge` item_list 0 B; `following/item_list/` 400; `inbox/notice_count/` 400 | probe output | F |
| E19 | Media: `playAddr` → HTTP **206**, `video/mp4`, `Content-Range`, `Accept-Ranges: bytes`, `ftyp isom … avc1 mp41`; cover → 206 `image/jpeg`; `aweme/v1/play/` → **403** | `probe_media.ps1` output | F |
| E20 | Per-item `bitrateInfo`: 4 variants — h264 540p 3.15 Mbps / h265 1080p 1.93 / h265 720p 0.95 / h265 540p 0.67; `format: mp4` | `foryou_items.json` | F |
| E21 | `robots.txt`: AI crawlers `Disallow: /`; `Disallow: /search?`, `/api/share/settings`, `/discover/trending/detail/` | `robots.body.txt` | F |
| E22 | External public research on `webmssdk` / `X-Bogus` / `X-Gnarly` / `msToken` | see `ACCESS_CONTROL_AND_LIMITATIONS.md` §3.3 | X |
| E23 | ytm-rs source audit (commit `8dca0ba`, v0.4.2, GPL-3.0-only) | `C:\Users\QuyetGuic\AppData\Local\Temp\opencode\ytm-rs` | F |
| E24 | ytm-rs `video.rs`: hand-written ISO-BMFF parser + `openh264` decode → `egui::ColorImage` | same | F |
| E25 | Prototype measurements p01–p04 (V1, still valid) | `prototypes/README.md` | F |
| E26 | `/foryou` repeated 4× returns the **same two** item ids | `foryou_repeat_ids.json` | F |
| E27 | TikTok **consumer Terms of Service**, `https://www.tiktok.com/legal/page/row/terms-of-service/en`, last updated **1 December 2025**, fetched 2026-12-14: §5 prohibits reverse engineering, bypassing access measures, incorporating the Services into another program/product, and automated scripts; §7A prohibits downloading/displaying Content without prior written consent | fetched page (not stored verbatim) | F |
| E28 | TikTok **Cookies Policy**, `https://www.tiktok.com/legal/cookie-policy`, last updated **4 November 2024**, fetched 2026-12-14: `sid_tt` retained **2 months** for login/status; `ttwid` retained **1 year** | fetched page | F |
| E29 | TikTok Support: **passkeys** page (Android 9+/iOS 16+ device-bound key), **2-step verification** (SMS, e-mail, authenticator, password), trusted devices, "log out of all devices" | support.tiktok.com pages | F |
| E30 | Google **OAuth 2.0 for native apps**: embedded `WKWebView` authorization returns `disallowed_useragent`; the system browser is required | developers.google.com | F |
| E31 | Microsoft **WebView2**: `ICoreWebView2CookieManager.GetCookies`, `ICoreWebView2Cookie.IsHttpOnly/IsSecure/SameSite/Expires`; per-app **user data folder** | learn.microsoft.com | F |
| E32 | Apple **`WKHTTPCookieStore.getAllCookies`**; `WKWebsiteDataStore` isolation | developer.apple.com | F |
| E33 | WebKitGTK **`webkit_cookie_manager_get_all_cookies`**; `WebKitWebsiteDataManager` base data directory / ephemeral | webkitgtk.org | F |
| E34 | `wry` **`cookies()`/`cookies_for_url()`**, `WebContext::new(Some(dir))`, `PageLoadEvent`, navigation/new-window handlers; macOS data-store identifier note | docs.rs/wry + E23 | F |
| E35 | `keyring` crate OS backends (Credential Manager, Keychain, Secret Service); no documented universal size limit — chunking required | docs.rs/keyring | F |

---

## 3. One-paragraph summary

TikTok Web is a React 18 server-rendered application behind Akamai, whose HTML carries a
`__UNIVERSAL_DATA_FOR_REHYDRATION__` JSON island and a 169-entry chunk manifest, and whose
data plane is a set of 203 `/api/…` routes that are normally signed by a separate
`webmssdk.js` VM. A plain HTTP client **already** obtains: the full anonymous For You sample
(two complete item objects, including signed MP4 URLs), a full user profile object, comment
threads and replies, default search suggestions, oEmbed, and range-addressable video bytes —
verified in this session, unsigned, mostly cookie-less. It does **not** obtain: feed
pagination, search results, user post lists, item-detail JSON, or any write action; those
return empty bodies or `400` without signed request parameters, and the WAF intermittently
replaces whole pages with a JavaScript challenge. That is an **access-control** story, not an
impossibility story: the native client is buildable, and its gap is concentrated in one
component — the signing/attestation layer — which this research does **not** reproduce. A
separate, opt-in login path can capture a real web session through an isolated WebView, but it
does not remove that gate and is legally adverse.

---

## 4. Authentication research status (Section 7)

| Area | Status | Evidence |
|---|---|---|
| Isolated WebView can read HttpOnly cookies on all three platforms | **Verified from vendor docs** | E31–E34 |
| Child-process WebView + disposable profile pattern | **Verified in reference source** | E23 |
| TikTok login methods offered on web | **Bundle-verified** | E11, E14, E29 |
| Google sign-in inside a WebView | **Blocked by provider** | E30 |
| QR, password, phone, 2FA, CAPTCHA inside a desktop WebView | **Plausible, unverified** | E29, E11 |
| Passkey sign-in on desktop web | **Unverified, possibly mobile-only** | E29 |
| Captured session accepted by native requests | **Unverified** | `[H]` |
| Captured session unlocks gated routes | **Unverified and doubted** | E18 |
| Session lifetime/refresh | **Partly documented, not end-to-end** | E28, E14 |
| Server-side logout | **Unknown** | `[U]` |
| Multi-account isolation design | **Designed; tests pending** | `ADR-0016` |
| Legal position for authenticated distribution | **Adverse** | E27 |
| Any TikTok login executed | **No** | — |

The design is in `AUTHENTICATION_ARCHITECTURE.md` and `ADR-0015`/`ADR-0016`. It is **not approved
for implementation or distribution**; it is a research deliverable with explicit gates.

---

## 5. Notes on the fixtures

* Raw captures under `fixtures/web/` contain **real public comments and usernames**. They are
  evidence, not content: do not quote individuals in documents, issues, or commits; use
  placeholders when an example is needed.
* Covers and media URLs in the captures are **expired or about to expire** (observed TTL ≈ 2 days).
  Reproduce a capture by re-fetching the page, not by reusing a stored CDN URL.
* The 1,462-byte WAF stub is stored as a **classifier fixture**. It must never be executed or
  parsed as a page; the only expected result is `Fetch::Challenge { bytes: 1462 }`.
* No production code exists in this package. It is research plus proposals; the next step is the
  architecture decision in `FINAL_RESEARCH_REPORT.md` §8.

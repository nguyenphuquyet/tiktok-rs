# Technical Feasibility Matrix

Investigated: 2026-12-14. This matrix classifies **technical feasibility only**. API availability
and legality are separate columns and are never allowed to decide the technical verdict.

Classification vocabulary (mission §7): `FEASIBLE` · `FEASIBLE WITH LIMITATIONS` ·
`ACCESS-CONTROLLED` · `UNVERIFIED` · `LEGALLY UNCLEAR` · `BLOCKED`.

`BLOCKED` requires demonstrated evidence of a technical or permission barrier. Nothing in this
document is `BLOCKED` merely because the official Developer API lacks a route.

---

## 1. Summary

| # | Feature | Technical verdict | Verified in session | Blocking mechanism |
|---|---|---|---|---|
| 1a | For You — anonymous sample | **FEASIBLE** | yes (E02/E20) | — |
| 1b | For You — paginated / personalised | **ACCESS-CONTROLLED** | route responds empty | B2 |
| 2 | Following feed | **ACCESS-CONTROLLED** | `400` observed | B2+B4 |
| 3 | Search (videos/users) | **ACCESS-CONTROLLED** | route responds empty | B2 |
| 4 | Search suggestions | **FEASIBLE WITH LIMITATIONS** | yes (E17) | keyword ignored |
| 5 | User profiles | **FEASIBLE WITH LIMITATIONS** | yes once (E03) | B5 intermittency; grid B2 |
| 6 | Video playback | **FEASIBLE** | yes (E19/E20) | — |
| 7 | Comments | **FEASIBLE** | yes (E15) | — |
| 8 | Replies | **FEASIBLE** | yes (E16) | — |
| 9 | Likes | **ACCESS-CONTROLLED** | write route not reachable | B2+B4 |
| 10 | Follow | **ACCESS-CONTROLLED** | write route not reachable | B2+B4 |
| 11a | Sharing — link/oEmbed/system | **FEASIBLE** | yes (E06) | — |
| 11b | Sharing — in-app DM | **ACCESS-CONTROLLED** | — | B2+B4 |
| 12 | Navigation / routing | **FEASIBLE** | yes (E02–E05) | B1 on some routes |
| 13a | Session — anonymous identity | **FEASIBLE** | yes (E14) | — |
| 13b | Session — signed-in account | **ACCESS-CONTROLLED** | — | B4 (user browser flow only) |
| 14 | Video details | **FEASIBLE WITH LIMITATIONS** | yes (E02) | other items need B2 |
| 15 | Captions / subtitles | **FEASIBLE WITH LIMITATIONS** | URLs present (E20) | only where offered |
| 16 | oEmbed previews | **FEASIBLE** | yes (E06) | — |
| 17 | Collections / playlists | **ACCESS-CONTROLLED** | — | B2+B4 |
| 18 | Notifications | **ACCESS-CONTROLLED** | `400` observed | B2+B4 |
| 19 | Direct messages | **ACCESS-CONTROLLED** | — | B2+B4 |
| 20 | LIVE | **UNVERIFIED** | — | not investigated |
| 21 | Premium/DRM content | **UNVERIFIED** | CSP only | B6 |
| 22 | Account security (passkeys) | **ACCESS-CONTROLLED** | — | B4 |

**Roll-up (25 rows):** FEASIBLE **8** (1a, 6, 7, 8, 11a, 12, 13a, 16) ·
FEASIBLE WITH LIMITATIONS **4** (4, 5, 14, 15) · ACCESS-CONTROLLED **11** (1b, 2, 3, 9, 10, 11b,
13b, 17, 18, 19, 22) · UNVERIFIED **2** (20, 21) · BLOCKED **0**.

> **There is no `BLOCKED` row.** That is a deliberate, evidence-based result: every capability
> that V1 marked `BLOCKED` is either observed working, observed returning data under a different
> route, or observed responding-but-restricted. The project does not claim any mainstream TikTok
> Web feature to be technically impossible.

Legality is **not** folded into the above. See §4.

---

## 2. Feature-by-feature

Each block answers the nine questions required by the mission (§6).

### 1a. For You — anonymous sample — **FEASIBLE**

1. **How the web does it:** SSR gateway embeds `webapp.foryou.video.itemList` for SEO exposure;
   the app then replaces it with `recommend/item_list` results after hydration.
2. **Interfaces:** `GET /foryou` → island; `POST/GET /api/recommend/item_list/` for the feed.
3. **Data:** 2 items × 48 fields, incl. `video` (28 keys), `author` (31 keys), `music` (18),
   `challenges`, `stats`, `textExtra`, `claInfo`.
4. **Dependencies:** one HTML GET; no cookies strictly needed.
5. **Reproduce?** Yes, directly.
6. **Verified:** 4/4 requests, 457–461 KB, same 2 item ids (E02/E26).
7. **Unknown:** whether the sample rotates per region/ab-bucket/day; whether `seo.abtest`'s
   `count: 50` can ever yield more than 2 items.
8. **Limits:** not paginated, not personalised, two items, may repeat.
9. **Approach:** parse island → render as the initial feed → when exhausted, show "Open in
   browser"/sign-in affordance instead of pretending to page.

### 1b. For You — paginated / personalised — **ACCESS-CONTROLLED**

1. **How:** `recommend/item_list` with signed parameters and a session.
2. **Interfaces:** `/api/recommend/item_list/`, `/api/prefetch/recommend/item_list/`.
3. **Data:** same item schema, plus `cursor`/`has_more`.
4. **Dependencies:** attestation (B2), session (B4) for personalisation.
5. **Reproduce?** Not without the boundary.
6. **Verified:** route returns `200 {"status_code":0}` unsigned (E18).
7. **Unknown:** the exact parameter set; whether `count`/`cursor` alone ever works with a fresh
   `ttwid`.
8. **Limits:** complete for pagination.
9. **Approach:** detect the gate, stop, present the limitation. Do not attempt to satisfy it.

### 2. Following feed — **ACCESS-CONTROLLED**

1. **How:** `following/item_list` with session; chunk `following-immersive-feed-layout`.
2. **Interfaces:** `/api/following/item_list/`, `/api/friends/item_list/`.
3. **Data:** item schema.
4. **Dependencies:** session *and* a follow graph (so it presupposes successful follows).
5. **Reproduce?** No.
6. **Verified:** `400`, 0 B (E18).
7. **Unknown:** whether a signed anonymous request returns an empty list or an error.
8. **Limits:** complete; also requires feature 10 to exist first.
9. **Approach:** unavailable state; no stub.

### 3. Search — **ACCESS-CONTROLLED**

1. **How:** `search/general/full`, `search/user/full`, `search/item/full`, `search/photo/full`;
   chunks `search`, `search-redesign`, `subroutes-search-{video,user,live,photo}`.
2. **Interfaces:** the four search routes; `/api/search/trending_list/`; `/api/trending/searchwords/`.
3. **Data:** mixed result list (item/user/type), per sub-route.
4. **Dependencies:** attestation; SSR page exists but contains **no** result data.
5. **Reproduce?** Only the page shell, not results.
6. **Verified:** `/search?q=cat` → 398,232 B HTML with scopes `app-context, biz-context,
   i18n, a-b` only (E04); `/api/search/general/full/` → 0 B (E18).
7. **Unknown:** whether `/api/search/trending_list/` is unsigned (worth one polite probe later).
8. **Limits:** results unavailable; UI shell fully designable.
9. **Approach:** build search UI, wire suggestions, and show a clear "search results require the
   web client" state.

### 4. Search suggestions — **FEASIBLE WITH LIMITATIONS**

1. **How:** `search/suggest/guide` on each keystroke; `search-word-bar` chunk.
2. **Interfaces:** `/api/search/suggest/guide/`.
3. **Data:** `{data[{word, group_id}], status_code, log_id}`; 10 entries.
4. **Dependencies:** none observed.
5. **Reproduce?** Yes, polished autocomplete.
6. **Verified:** 200, 846/885 B, two keywords (E17).
7. **Unknown:** per-query relevance; the route that returns query-specific suggestions.
8. **Limits:** returned list looked like regional trending, identical for two different keywords.
9. **Approach:** ship as "trending / suggested searches" labelled honestly; upgrade to per-query
   if a working route is found.

### 5. User profiles — **FEASIBLE WITH LIMITATIONS**

1. **How:** SSR `webapp.user-detail`; app then calls `user/detail` and `post/item_list`.
2. **Interfaces:** `GET /@<uniqueId>`; `/api/user/detail/`; `/api/post/item_list/`.
3. **Data:** `userInfo.user` (39 keys: `id`, `uniqueId`, `nickname`, avatars, `signature`,
   `createTime`, `verified`, `secUid`, privacy settings, `profileTab`), `stats` (7), `statsV2` (7,
   string-encoded for large numbers), `shareMeta`.
4. **Dependencies:** one HTML GET.
5. **Reproduce?** Metadata yes; video grid no.
6. **Verified:** 414,891 B once with complete object, `itemList: []` (E03); later `WAF` (B5).
7. **Unknown:** whether `itemList` is ever populated for ordinary creators; why `@tiktok` (1,526
   videos) returned `[]`.
8. **Limits:** intermittent availability; no video grid; no "who they follow" without B2.
9. **Approach:** cache aggressively; render profile header from island; grid shows a
   "requires web client" panel.

### 6. Video playback — **FEASIBLE**

1. **How:** `xgplayer` + MSE for the app; `<video>` for embeds; feeds from `playAddr`/`bitrateInfo`.
2. **Interfaces:** CDN URLs in the item JSON; `aweme/v1/play` redirector.
3. **Data:** 4 variants per item — h264 540p 3.15 Mbps; h265 1080p 1.93; h265 720p 0.95;
   h265 540p 0.67; `format: mp4`; `DataSize`, `FileHash`, `FileCs`, `UrlKey`.
4. **Dependencies:** HTTP Range.
5. **Reproduce?** Yes, verified end-to-end at the byte level.
6. **Verified:** `206`, `video/mp4`, `Accept-Ranges: bytes`,
   `Content-Range: bytes 0-2047/2388703`, `ftyp isom … avc1 mp41` (E19).
7. **Unknown:** URL TTL/expiry semantics (`x-expires` observed as a future epoch), CDN warm-up
   behaviour, hotlink referer requirements (none observed).
8. **Limits:** h265 needs an HEVC decoder; the h264 variant is always present in the sample.
9. **Approach:** `RUST_CLIENT_ARCHITECTURE.md` §5 / `NATIVE_MEDIA_ARCHITECTURE.md`.

### 7. Comments — **FEASIBLE**

1. **How:** `comment/list` on panel open; `comment-sidebar` chunk.
2. **Interfaces:** `/api/comment/list/`.
3. **Data:** `comments[]` (37 keys), `total`, `cursor`, `has_more`, `reply_style`,
   `has_filtered_comments`, `top_gifts`, `log_pb`.
4. **Dependencies:** none.
5. **Reproduce?** Yes, including pagination.
6. **Verified:** 200, 20,914 B, `total: 2424`, 5/page, cursor paging, works cookie-less (E15).
7. **Unknown:** max page size; behaviour at deep cursors; whether rate limits apply at scale.
8. **Limits:** read-only; write is feature 9-adjacent and gated.
9. **Approach:** virtualised list + "load more" using `cursor`/`has_more`.

### 8. Replies — **FEASIBLE**

1. **How:** `comment/list/reply` when a thread is expanded.
2. **Interfaces:** `/api/comment/list/reply/`.
3. **Data:** replies with `reply_id`, `reply_to_reply_id`, `thread_id`, `reply_comment_total`.
4. **Dependencies:** a parent `cid`.
5. **Reproduce?** Yes, two-level threads.
6. **Verified:** 200, 19,091 B, 5 replies (E16).
7. **Unknown:** deeper-than-two nesting semantics.
8. **Limits:** read-only.
9. **Approach:** lazy-expand threads; show `view more replies (n)` from `reply_comment_total`.

### 9. Likes — **ACCESS-CONTROLLED**

1. **How:** `commit/item/digg` (item) and `comment/digg` (comment).
2. **Interfaces:** `/api/commit/item/digg/`, `/api/comment/digg/`.
3. **Data:** posted form; response **[U]**.
4. **Dependencies:** session + CSRF + attestation.
5. **Reproduce?** No.
6. **Verified:** route exists in bundles only (E13).
7. **Unknown:** response shape, idempotency, whether a like requires attestation beyond CSRF.
8. **Limits:** complete.
9. **Approach:** show counts (available in items/comments); disable the action with an explanation.

### 10. Follow — **ACCESS-CONTROLLED**

Same shape as 9, with `/api/commit/follow/user/`, `/api/follow/`,
`/api/user/following/request/list/`, `/api/commit/follow/request/{approve,reject}/`.
**[F]** `author.relation` exists in item JSON, so the *state* is observable; the *transition* is
gated. Approach: render state, disable the control.

### 11a. Sharing — link / oEmbed / system — **FEASIBLE**

1. **How:** canonical URL + `oembed` + `navigator.share`.
2. **Interfaces:** `GET /oembed?url=…`; canonical `https://www.tiktok.com/@<u>/video/<id>`.
3. **Data:** `{version, type, width, height, html, provider_url, provider_name,
   embed_product_id, embed_type}`.
4. **Dependencies:** none.
5. **Reproduce?** Yes.
6. **Verified:** 200, 542 B (E06).
7. **Unknown:** whether oEmbed is rate-limited.
8. **Limits:** no in-app DM share.
9. **Approach:** copy link, system share sheet, render embed HTML in a sandboxed surface.

### 11b. Sharing — in-app DM — **ACCESS-CONTROLLED** (`/api/im/*`, `wss://im-ws-sg.tiktok.com/ws/v2`).

### 12. Navigation / routing — **FEASIBLE**

1. **How:** React Router with route-per-chunk; sidebar + top bar.
2. **Interfaces:** all page URLs in `TIKTOK_WEB_ARCHITECTURE.md` §5.
3. **Data:** none (shells).
4. **Dependencies:** none.
5. **Reproduce?** Yes — every shell is reachable; some are WAF-challenged (`/`, `/@u/video/<id>`).
6. **Verified:** E02–E05.
7. **Unknown:** deep-link parse rules; redirects for `/@u/video/<id>` when challenged.
8. **Limits:** route shells are not content.
9. **Approach:** native router with the same URL grammar, shareable URLs, back/forward.

### 13a. Session — anonymous — **FEASIBLE** (see `AUTHENTICATION_AND_SESSION.md` §2).
### 13b. Session — signed-in — **ACCESS-CONTROLLED** (user-driven browser flow only).

### 14. Video details — **FEASIBLE WITH LIMITATIONS**

1. **How:** video-detail route + `item/detail` API; `modules-video-detail-mode` chunk.
2. **Interfaces:** `/@<u>/video/<id>`; `/api/item/detail/`; SSR item JSON.
3. **Data:** full item schema, incl. covers, `zoomCover`, `volumeInfo`, `claInfo`, `textExtra`,
   `challenges`, `music`, `stats`.
4. **Dependencies:** for non-SSR items, B2.
5. **Reproduce?** For items that appear in the feed SSR, fully; otherwise no.
6. **Verified:** 48-key item objects (E02/E20); `/@tiktok/video/<id>` WAF (E01);
   `/api/item/detail/` empty (E18).
7. **Unknown:** whether any route returns item detail unsigned (e.g. `reflow/item/detail`).
8. **Limits:** content coverage depends on where the item was first seen.
9. **Approach:** treat the item cache as the source of detail; deep links resolve from cache, else
   show "open in browser".

### 15. Captions — **FEASIBLE WITH LIMITATIONS**
`claInfo.captionInfos[]` and `subtitleInfos[]` carry `webvtt` URLs with `expire`, `subID`,
`isAutoGen`, `languageCode` (E20). Verified presence, not fetch. Approach: WebVTT parser, no
translation feature (that route is gated: `/tiktok/cla/subtitle_translation/get/v1/`).

### 16. oEmbed — **FEASIBLE** (see 11a).

### 17–19. Collections/playlists, notifications, DMs — **ACCESS-CONTROLLED** (routes known, all
session+attestation scoped; `notice_count` returned `400`).

### 20. LIVE — **UNVERIFIED**: `webcastApi`, `webcastRootApi`, `multi-guest-room`,
`live-action-bar`, `cinema-mode-live-content` chunks exist; no request was made.
### 21. Premium/DRM — **UNVERIFIED**: ExpressPlay hosts in CSP; no DRM item observed.
### 22. Passkeys/account security — **ACCESS-CONTROLLED**: cannot be reimplemented (RP-ID bound).

---

## 3. Dependency graph of the features

```
anonymous identity ──► HTML/SSR parse ──┬─► For You sample ──► Video details ──► Playback
                                        ├─► Profile metadata
                                        └─► Navigation shells

comment/list ──► Comments ──► Replies
oembed ──► Sharing (link)

[attestation] ──┬─► feed pagination
                ├─► search results
                ├─► profile grid
                ├─► item detail (non-SSR)
                └─► all writes ──► needs [session] ──► Following, Likes, Follow, DMs, Notifications
```

**[A]** Everything below the `[attestation]` line is one component; everything above it is
ordinary application work. This is why the architecture treats attestation as an explicit,
isolated capability with a hard stop.

---

## 4. Legal column (kept separate)

| Group | Legal status | Note |
|---|---|---|
| Official API routes (V1 matrix) | governed by Developer Terms + app review | not revisited here |
| SSR pages, `oembed`, `robots.txt`-allowed paths | **LEGALLY UNCLEAR** | public pages, but consumer Terms restrict automated access |
| `/api/comment/*`, `/suggest/guide` unsigned reads | **LEGALLY UNCLEAR** | undocumented interfaces; no explicit permission |
| Media CDN URLs handed out in SSR | **LEGALLY UNCLEAR** | access is trivially available; redistribution is a separate question |
| Attestation bypass | **prohibited by project policy** and adverse under ToS | not a feasibility question |
| DRM content | **BLOCKED by law** in most jurisdictions (anti-circumvention) | do not implement |

No technical verdict in §1 depends on this column.

---

## 5. What would change these verdicts

1. Evidence that `recommend/item_list` works with only `ttwid` + common params → 1b becomes
   FEASIBLE.
2. Evidence that a profile's `itemList` is SSR'd for ordinary accounts → 5 becomes FEASIBLE.
3. A published, permitted partner path for web-equivalent reads → several rows become legally
   clear (not technically different).
4. Evidence of an unsigned item-detail route → 14 becomes FEASIBLE.
5. Evidence that suggestions honour `keyword` with an extra non-secret parameter → 4 becomes
   FEASIBLE.

All five are listed as questions in `OPEN_QUESTIONS.md`.

---

## 6. Appendix — authentication and multi-account (Section 7)

Added 2026-12-14. These rows are **additive** and do not alter the 25-row summary in §1. They
classify the login/session surfaces, which have different dependencies (browser engine, keyring,
third-party providers) from the read data plane.

| # | Capability | Technical verdict | Verified | Blocking mechanism |
|---|---|---|---|---|
| A1 | Official OAuth — desktop loopback + PKCE | **FEASIBLE WITH LIMITATIONS** | redirect half yes (p01); token exchange no | `client_secret` → broker; scopes exclude web feed |
| A2 | Isolated-WebView web-session login | **FEASIBLE WITH LIMITATIONS** | mechanism APIs verified (E31–E34); end-to-end no | account required; legal; provider constraints |
| A3 | Password / e-mail / phone login in WebView | **UNVERIFIED** | offered on web (E11/E14) | desktop WebView completion untested |
| A4 | QR login in WebView | **UNVERIFIED** | chunk + i18n (E11) | untested |
| A5 | Passkey / WebAuthn login | **UNVERIFIED** | chunks (E11); mobile-framed support (E29) | platform authenticator availability |
| A6 | Third-party provider login | **CONDITIONAL** | Google blocked (E30) | embedded-UA policy; provider terms |
| A7 | 2SV / CAPTCHA completion | **FEASIBLE WITH LIMITATIONS** | user-driven; support docs (E29) | human must complete; app must not interact |
| A8 | Identity-only session capture | **FEASIBLE WITH LIMITATIONS** | HttpOnly readable (E31–E34); policy designed | exact cookie set unknown (Q26) |
| A9 | Session persistence across restarts | **UNVERIFIED** | cookies are HTTP state `[A]` | server acceptance unverified (Q32) |
| A10 | Multi-account isolation and switching | **FEASIBLE WITH LIMITATIONS** | per-account isolation designed | zero-bleed tests pending; macOS <14 (Q36) |
| A11 | Authenticated writes | **ACCESS-CONTROLLED** | E18 + write routes | attestation + CSRF |
| A12 | Authenticated feed pagination / search | **ACCESS-CONTROLLED** | E18 | attestation |

**Auth roll-up:** FWL **5** · UNVERIFIED **4** · CONDITIONAL **1** · ACCESS-CONTROLLED **2** ·
**BLOCKED 0**.

**Why nothing is BLOCKED:** the login mechanism is documented and the cookie APIs exist. What is
missing is evidence that TikTok accepts the handoff end-to-end, and permission to distribute. Neither
is a demonstrated technical impossibility, so neither is labelled BLOCKED.

**Legal column (separate):** `LEGAL_AND_COMPLIANCE.md` §18–§21. The consumer Terms are adverse
(E27); no technical verdict here depends on that column, and no legal verdict becomes clear because
the mechanism works.

**What would change these verdicts:**

1. An authorized-account run where a captured session makes native requests → A2/A9 become
   FEASIBLE (still not for gated routes).
2. Evidence that the session is rejected without browser attestation → A2/A9 become BLOCKED (the
   only way this table produces a BLOCKED row).
3. A partner agreement or written permission → the legal column changes, not the technical one.
4. Proof that a desktop WebView completes passkey or provider flows → A5/A6 change.
5. p05/p06 results → A8/A10 stay FWL or are amended with the measured limitation.

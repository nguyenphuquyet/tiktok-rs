# API Capability Matrix (V2)

Investigated: 2026-12-14. Supersedes the V1 version of this file.

**What changed and why.** V1's matrix had 35 rows drawn from *official Developer API* surfaces only
(8 FEASIBLE / 11 FWL / 15 BLOCKED / 1 UNVERIFIED). That matrix measured *vendor permission*, not
*technical capability*, so it could not answer the mission's question. V2 keeps the official-API
evidence in `TIKTOK_OFFICIAL_API.md` (unchanged, still valid) and replaces this file with an
**interface matrix over the interfaces a TikTok-Web-equivalent client actually uses**: SSR pages,
hydration islands, `/api/…` routes, CDN media, and oEmbed.

Confidence: `V` = verified live this session · `O` = observed responding but empty/refused ·
`B` = bundle evidence only.

---

## 1. Read interfaces

| # | Interface | Method | Purpose | Auth | Attestation | Status | Class | Notes |
|---|---|---|---|---|---|---|---|---|
| R1 | `/foryou` | GET | SSR feed sample | none | no | **V** 4/4, 457–461 KB | FEASIBLE | `webapp.foryou.video.itemList`, 2 items |
| R2 | `/@<uniqueId>` | GET | SSR profile | none | no | **V** once (414 KB), then WAF | FWL | `webapp.user-detail`, `itemList: []` |
| R3 | `/explore` | GET | SSR category list | none | no | **V** 407 KB | FEASIBLE (shell) | 21 categories, no items |
| R4 | `/search?q=` | GET | SSR search page | none | no | **V** 398 KB | ACCESS-CONTROLLED (results) | page only, no result scope |
| R5 | `/tag/<tag>` | GET | SSR hashtag page | none | no | **V** 403 KB | ACCESS-CONTROLLED (items) | no data scope |
| R6 | `/discover` | GET | SSR discover page | none | no | **V** 401 KB | ACCESS-CONTROLLED | no data scope |
| R7 | `/music/<slug>` | GET | SSR sound page | none | no | **V** 403 KB | ACCESS-CONTROLLED | no data scope |
| R8 | `/player/v1/<id>` | GET | embeddable player | none | no | **V** 38,794 B | FEASIBLE (embed) | shell only; loads own bundle |
| R9 | `/oembed?url=` | GET | link preview | none | no | **V** 542 B | FEASIBLE | iframe HTML |
| R10 | `/robots.txt` | GET | crawl rules | none | no | **V** 1,567 B | FEASIBLE | AI bots disallowed; `/search?` disallowed |
| R11 | `/api/comment/list/` | GET | comments | **none** | no | **V** 20,914 B | FEASIBLE | 5/page, `total`, `cursor`, `has_more` |
| R12 | `/api/comment/list/reply/` | GET | replies | **none** | no | **V** 19,091 B | FEASIBLE | `reply_id`, `reply_to_reply_id` |
| R13 | `/api/search/suggest/guide/` | GET | suggestions | none | no | **V** 846–885 B | FWL | keyword appears ignored |
| R14 | `/api/item/detail/` | GET | item JSON | none | **yes** | **O** 0 B | ACCESS-CONTROLLED | silent gate |
| R15 | `/api/user/detail/` | GET | user JSON | none | **yes** | **O** 0 B | ACCESS-CONTROLLED | silent gate |
| R16 | `/api/recommend/item_list/` | GET | feed pages | none | **yes** | **O** `{"status_code":0}` | ACCESS-CONTROLLED | silent gate |
| R17 | `/api/search/general/full/` | GET | search results | none | **yes** | **O** 0 B | ACCESS-CONTROLLED | |
| R18 | `/api/post/item_list/` | GET | user videos | none | **yes** | **O** 0 B | ACCESS-CONTROLLED | |
| R19 | `/api/music/item_list/` | GET | sound videos | none | **yes** | **O** 0 B | ACCESS-CONTROLLED | |
| R20 | `/api/challenge/item_list/` | GET | hashtag videos | none | **yes** | **O** 0 B | ACCESS-CONTROLLED | |
| R21 | `/api/following/item_list/` | GET | following feed | **session** | **yes** | **O** 400 | ACCESS-CONTROLLED | |
| R22 | `/api/inbox/notice_count/` | GET | notifications | **session** | **yes** | **O** 400 | ACCESS-CONTROLLED | |
| R23 | `/api/explore/category_list/` | GET | categories | none | **[U]** | B | UNVERIFIED | SSR already provides them |
| R24 | `/api/search/trending_list/` | GET | trending searches | none | **[U]** | B | UNVERIFIED | not probed |
| R25 | `/api/related/item_list/` | GET | related videos | none | **[U]** | B | UNVERIFIED | not probed |
| R26 | `/api/reflow/item/detail/` | GET | item detail (alt) | none | **[U]** | B | UNVERIFIED | candidate unsigned detail route |
| R27 | `/api/clips/item/detail/` | GET | item detail (alt) | none | **[U]** | B | UNVERIFIED | candidate unsigned detail route |
| R28 | `/api/comment/search/sug/user/` | GET | @-mention suggest | **[U]** | **[U]** | B | UNVERIFIED | |

## 2. Write interfaces (bundle evidence only — **not attempted**)

| # | Interface | Method | Purpose | Requires | Status | Class |
|---|---|---|---|---|---|---|
| W1 | `/api/commit/item/digg/` | POST | like a video | session + csrf + attestation | B | ACCESS-CONTROLLED |
| W2 | `/api/comment/digg/` | POST | like a comment | session + csrf + attestation | B | ACCESS-CONTROLLED |
| W3 | `/api/commit/follow/user/` | POST | follow/unfollow | session + csrf + attestation | B | ACCESS-CONTROLLED |
| W4 | `/api/comment/publish/` | POST | post a comment | session + csrf + attestation | B | ACCESS-CONTROLLED |
| W5 | `/api/item/collect/` | POST | favourite | session + csrf + attestation | B | ACCESS-CONTROLLED |
| W6 | `/api/dislike/item/` | POST | not interested | session + csrf + attestation | B | ACCESS-CONTROLLED |
| W7 | `/api/user/block/` | POST | block | session + csrf + attestation | B | ACCESS-CONTROLLED |
| W8 | `/v1/message/send` | POST | DM | session + attestation | B | ACCESS-CONTROLLED |

## 3. Media interfaces

| # | Interface | Method | Purpose | Auth | Status | Class |
|---|---|---|---|---|---|---|
| M1 | `https://v16-webapp.tiktok.com/…` (from `bitrateInfo[].PlayAddr.UrlList[0]`) | GET + `Range` | progressive MP4 | none | **V** 206, `video/mp4`, `Accept-Ranges` | FEASIBLE |
| M2 | `https://p16/p19-common-sign.tiktokcdn.com/…` (covers) | GET + `Range` | JPEG covers | none | **V** 206, `image/jpeg` | FEASIBLE |
| M3 | `https://www.tiktok.com/aweme/v1/play/?…` | GET | media redirector | browser context | **V** 403 | ACCESS-CONTROLLED |
| M4 | `…/tplv-…:100:100.jpeg` (avatars) | GET | avatars | none | **V** via item JSON | FEASIBLE |
| M5 | `fp-/wv-tiktok.service.expressplay.com` | — | DRM licence | **[U]** | CSP only | UNVERIFIED |

## 3A. Session interfaces (Section 7; not counted in the 41)

Added 2026-12-14. These are **client-side/process interfaces**, not additional TikTok routes. They
are listed separately so the 41-interface roll-up stays comparable with V2.

| # | Interface | Kind | Purpose | Status | Class |
|---|---|---|---|---|---|
| S1 | Isolated WebView login surface | child process + platform WebView | render TikTok's login, no native credential UI | **V** mechanisms (E31–E34); e2e `[U]` | FEASIBLE WITH LIMITATIONS |
| S2 | Cookie store enumeration | host API | read HttpOnly session cookies | **V** vendor docs (E31–E34) | FEASIBLE |
| S3 | Session store | OS keyring | sealed, chunked snapshot | **V** API; e2e `[U]` | FEASIBLE WITH LIMITATIONS |
| S4 | Session probe | `GET /foryou` + classifier | distinguish authenticated / anonymous / challenge | **[H]** | UNVERIFIED |
| S5 | Account registry / switch | process + SQLite | multi-account, epoch fencing | designed | FEASIBLE WITH LIMITATIONS |
| S6 | Server-side logout | unknown | remote revocation | **[U]** | UNVERIFIED |
| S7 | Third-party OAuth in WebView | provider page | Google/Apple/Facebook/LINE/Kakao | Google **blocked** (E30); rest `[U]` | CONDITIONAL |
| S8 | Passkey login | WebAuthn in WebView | user authentication | **[U]** | UNVERIFIED |
| S9 | QR login | TikTok page | phone-driven auth | **[H]** | UNVERIFIED |

**Session roll-up:** FWL **3** (S1, S3, S5) · FEASIBLE **1** (S2) · UNVERIFIED **4** (S4, S6, S8,
S9) · CONDITIONAL **1** (S7) · **BLOCKED 0**.

`[A]` No session interface adds a TikTok route to §1 or §2. The only new network call is the probe,
which reuses `/foryou` and the existing WAF classifier.

---

## 4. Roll-up

| Class | Count | Ids |
|---|---|---|
| **FEASIBLE** | 10 (7 reads + 3 media) | R1, R3, R8, R9, R10, R11, R12, M1, M2, M4 |
| **FEASIBLE WITH LIMITATIONS** | 2 | R2, R13 |
| **ACCESS-CONTROLLED** | 22 (13 reads + 8 writes + 1 media) | R4–R7, R14–R22, W1–W8, M3 |
| **UNVERIFIED** | 7 | R23–R28, M5 |
| **BLOCKED** | 0 | — |
| **Total** | **41 interfaces** | 28 reads + 8 writes + 5 media |

`[A]` The 41 above exclude the nine session interfaces in §3A, which are client/process surfaces
rather than TikTok routes. Counting them would make the total incomparable with V2 for no gain.

> Exact counts are less important than the *ordering*: reads are mostly open, writes are not, and
> the gated reads are gated by **one** mechanism (attestation), while writes are gated by **two**
> (attestation + session).

## 5. Consistency with V1's official-API matrix

V1's 35-row official-API matrix is **not repealed**; it remains a correct description of the
vendor-sanctioned surface, and its 15 `BLOCKED` rows are correct *as statements about the
Developer API*. The error was treating that matrix as the feasibility answer. Both now coexist:

* `TIKTOK_OFFICIAL_API.md` — what the vendor supports (35 rows).
* this file — what the web client actually does, and what an independent client can observe.

## 6. Parameter craft notes for implementers

* `aid=1988` on every `/api/` call.
* `cursor`/`count` for pagination; `has_more` decides loop termination, not `total`.
* Numeric fields frequently arrive **as strings** at large magnitudes (`statsV2`, `DataSize`).
  Model both: `#[serde(deserialize_with = "de_string_or_number")]`.
* Every object has optional/new keys; use `#[serde(default)]` and never fail a page on one field.
* Empty body ≠ empty result. Distinguish `0 bytes` (gate) from `{"status_code":0}` (empty list).
* Do not send invented parameters. If a route needs something you cannot legitimately obtain,
  record `Unavailable` and stop.

## 7. Endpoints explicitly out of scope

`/api/policy/notice/*`, `/api/privacy/*`, `/api/v1/item/create/*`, `/api/upload/image2/`,
`/aweme/v1/upload/*`, `/api/register/*`, `/api/v3/register/*` — publishing, privacy mutation and
registration are outside a viewer client, and several require account creation flows.

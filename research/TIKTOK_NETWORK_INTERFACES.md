# TikTok Network Interfaces

Investigated: 2026-12-14 (UTC). Sources: public static bundles (E13), live probes against
`www.tiktok.com` with anonymous cookies (E14–E18), and the SSR hydration islands (E02/E03).
No account, no signing, no challenge solving.

Confidence markers: **[F]** verified in this session · **[A]** inferred · **[U]** unknown.

---

## 1. How the interface surface was discovered

1. Public JS bundles referenced by SSR pages were downloaded (9 files, incl. the 559,786-byte
   `webapp-desktop` bundle and the 247,930-byte `webmssdk`). Static extraction yielded
   **203 distinct `/api/…` paths** and **10 `/aweme/v1|v2/…` paths** (E13).
2. Each capability in the mission was mapped to the route(s) that implement it.
3. Twelve routes were probed live with anonymous cookies **and** (for comments) without cookies.
   Probes used only documented-in-bundle parameters (`aid`, `itemId`, `aweme_id`, `count`,
   `cursor`, `keyword`, `secUid`, `musicID`, `challengeID`) — no invented signature parameters,
   no captured tokens.
4. Results were recorded verbatim; empty/refused responses are reported as such (E18).

**[A]** A route existing in a bundle is *evidence that the web app calls it*, not evidence that
an independent client may call it successfully. The two are separated in every table below by
the "Verified" column.

---

## 2. Request conventions

**[F]** from observed and bundle-derived routes:

* Base: `https://www.tiktok.com`
* App id: `aid=1988` appears in bundle defaults and in every working probe.
* Pagination: `cursor` (integer, opaque position) and `count` (page size); responses carry
  `cursor`, `has_more`, `total`.
* Encoding: query string for reads; `application/x-www-form-urlencoded` bodies for writes
  (bundle evidence only, **[U]** unverified).
* Response: `application/json; charset=utf-8`, camelCase keys, `status_code: 0` on success.
* Deviations observed: `item/detail/`, `user/detail/`, `search/general/full/`, `post/item_list/`
  return `200` with **zero-length** body when unsatisfied (not `4xx`); `following/item_list/`
  and `inbox/notice_count/` return `400` with zero length.
* **[F]** No `X-Bogus`/`X-Gnarly`/`msToken`/`_signature` symbol exists in the app bundles; those
  are produced by `webmssdk.js` (E12, E22).

---

## 3. Route catalogue (203 paths, grouped)

Extracted from bundles only (E13). Names are reproduced as found; they are TikTok's naming, not
invented. Routes marked ✔ behaved as described in §4 when probed.

### 3.1 Feed and discovery

`/api/recommend/item_list/` ✔empty · `/api/prefetch/recommend/item_list/` ·
`/api/preload/item_list/` · `/api/following/item_list/` ✔400 · `/api/friends/item_list/` ·
`/api/post/item_list/` ✔empty · `/api/post/item_list/v1/` · `/api/creator/item_list/` ·
`/api/explore/item_list/` · `/api/prefetch/explore/item_list/` · `/api/explore/category_list/` ·
`/api/related/item_list/` · `/api/reflow/recommend/item_list/` · `/api/fyp/interest/` ·
`/api/dislike/item/` · `/api/impression/write/` · `/api/record/impression/action/`

### 3.2 Items and media metadata

`/api/item/detail/` ✔empty · `/api/clips/item/detail/` · `/api/item/availability/` ·
`/api/item/collect/` · `/api/reflow/item/detail/` · `/api/im/item_detail/`

### 3.3 Search

`/api/search/general/full/` ✔empty · `/api/search/item/full/` · `/api/search/photo/full/` ·
`/api/search/user/full/` · `/api/search/user/preview/` · `/api/search/trending_list/` ·
`/api/search/you_may_like/` · `/api/trending/searchwords/` ·
`/api/search/suggest/guide/` ✔works · `/api/comment/search/sug/user/`

### 3.4 Profiles and relationships

`/api/user/detail/` ✔empty · `/api/user/detail/self/` · `/api/user/list/` ·
`/api/user/settings/` · `/api/update/profile` · `/api/uniqueid/check/` ·
`/api/commit/follow/user/` · `/api/follow/` · `/api/user/following/request/list/` ·
`/api/commit/follow/request/{approve,reject}/` · `/api/user/block/` · `/api/block/user_list/` ·
`/api/recommend/user/`

### 3.5 Engagement

`/api/commit/item/digg/` · `/api/comment/publish/` · `/api/comment/digg/` ·
`/api/comment/delete/` · `/api/item/collect/` · `/api/dislike/item/`

### 3.6 Comments

`/api/comment/list/` ✔works · `/api/comment/list/reply/` ✔works · `/api/comment/search/user/`

### 3.7 Collections, playlists, mixes

`/api/collection/{create,delete,detail,item_list,modify_info,modify_items,move_items,candidate/item_list}/` ·
`/api/playlist/{create_with_items,delete,modify_items,modify_order,name_check,update}/` ·
`/api/mix/{detail,item_list}/` · `/api/favorite/item_list/` · `/api/user/collect/item_list/` ·
`/api/user/playlist/` · `/api/user/music_list/`

### 3.8 Challenge / sound / topic / POI / sticker / drama

`/api/challenge/{detail,item_list,item_list/newtab,related}/` ·
`/api/music/{detail,item_list,item_list/newtab}/` · `/api/topic/item_list/` ·
`/api/poi/{detail,item_list}/` · `/api/sticker/{detail,item_list}/` ·
`/api/drama/{detail,theme/drama_list,episode/item_list,filter/category_list,watch_history,...}/` ·
`/api/question/{detail,item_list}/` · `/api/at/default/list/`

### 3.9 Notifications and messaging

`/api/inbox/notice_count/` ✔400 · `/api/inbox/notice_list/` · `/api/notice/count/` ·
`/api/notice/multi/` · `/api/notice/digg/list/` · `/api/chat/detail/` · `/api/im/*` ·
`wss://im-ws-sg.tiktok.com/ws/v2` (from `api-domains`, E09)

### 3.10 Sharing, reporting, misc

`/api/sharer/info/` · `/api/recommend/embed_videos/` · `/api/dislike/item/` ·
`/api/report` (web) · `/api/policy/notice/*` · `/api/reddot/report` ·
`/api/seo/{translate/comment,translate/item_info,kap/related_keywords,keyword/item_tags}/` ·
`/aweme/v1/content/translation/` · `/aweme/v1/translation/description/` ·
`/api/cla`-family via `/tiktok/cla/subtitle_translation/get/v1/`

**[A]** The catalogue is broad enough that "the web client has no interface for X" is not a
supportable claim for any mainstream feature. The correct claim is always about *reachability*.

---

## 4. Verified interface behaviour

### 4.1 `GET /api/comment/list/` — comment thread

| Field | Value |
|---|---|
| Purpose | Top-level comments for one item |
| Method | `GET` |
| URL | `https://www.tiktok.com/api/comment/list/` |
| Parameters | `aid=1988`, `aweme_id=<item id>`, `count`, `cursor` |
| Body | none |
| Response | `{comments[], cursor, has_more, total, reply_style, extra, log_pb, top_gifts, has_filtered_comments, alias_comment_deleted, cache_status, status_code, status_msg}` |
| Comment fields | 37 keys incl. `cid`, `text`, `create_time` (epoch s), `digg_count`, `reply_comment_total`, `reply_comment`, `thread_id`, `reply_id`, `reply_to_reply_id`, `user_digged`, `image_list`, `text_extra`, `label_list`, `comment_language`, `translated_text_extra` |
| `user` fields | 31 keys incl. `uid`, `unique_id`, `sec_uid`, `nickname`, `avatar_thumb{uri,url_list}`, `custom_verify`, `enterprise_verify_reason`, `predicted_age_group` |
| Auth | **none required** — worked with anonymous cookies *and* with no cookies at all |
| Verified | **YES**: `200`, 20,914 B; `total: 2424`; `has_more: 1`; 5 comments; repeat 2/2; `cursor=5` returned a different page |
| Dependencies | none observed |
| Confidence | **F** |

**[F]** Absence of `X-Bogus`-class parameters did not matter for this route. **[A]** Comment
read is either not attestation-gated or gated only at high volume; the latter is consistent with
the observed `total`-based pagination.

### 4.2 `GET /api/comment/list/reply/` — replies

| Field | Value |
|---|---|
| Purpose | Replies under one comment |
| URL | `https://www.tiktok.com/api/comment/list/reply/` |
| Parameters | `aid=1988`, `item_id`, `comment_id`, `count`, `cursor` |
| Response | `{status_code, comments[], cursor, has_more, total, extra, log_pb, status_msg}` |
| Reply fields | 34 keys incl. `cid`, `text`, `reply_id`, `reply_to_reply_id`, `thread_id`, `digg_count`, `user` |
| Auth | none required |
| Verified | **YES**: `200`, 19,091 B, 5 replies; `reply_id` = parent comment id; `reply_to_reply_id: 0` for first level |
| Confidence | **F** |

**[A]** `reply_to_reply_id` non-zero is the marker for second-level threading, so a native client
can render a two-level thread using these two routes alone.

### 4.3 `GET /api/search/suggest/guide/` — suggestions

| Field | Value |
|---|---|
| Purpose | Query suggestions for the search box |
| URL | `https://www.tiktok.com/api/search/suggest/guide/` |
| Parameters | `aid=1988`, `keyword` |
| Response | `{data[{word, group_id}], status_code, status_msg, log_id}`; 10 entries |
| Auth | none required |
| Verified | **YES** (200, 846–885 B) **but** the `keyword` appears **ignored**: `keyword=cat` and `keyword=travel` returned near-identical lists dominated by regional trending terms |
| Confidence | **F** for "endpoint responds"; **U** for "query-specific suggestions" |

**[A]** Either the route requires an additional signed parameter to personalise/qualify the query,
or `suggest/guide` is by design a "guide" (trending) endpoint and the per-query endpoint is a
different route not present in the scanned bundles (`search-word-bar` chunk may hold it).

### 4.4 Routes that returned nothing

| Route | Probe | Result | Interpretation |
|---|---|---|---|
| `/api/item/detail/` | `?aid=1988&itemId=<id>` | `200`, **0 B** | gated; no error signal |
| `/api/user/detail/` | `?aid=1988&uniqueId=tiktok` | `200`, **0 B** | gated |
| `/api/recommend/item_list/` | `?aid=1988&count=6&cursor=0` | `200`, `{"status_code": 0}` | gated, empty list |
| `/api/search/general/full/` | `?aid=1988&keyword=cat&count=5&cursor=0` | `200`, **0 B** | gated |
| `/api/post/item_list/` | `?aid=1988&secUid=…` | `200`, **0 B** | gated |
| `/api/music/item_list/` | `?aid=1988&musicID=…` | `200`, **0 B** | gated |
| `/api/challenge/item_list/` | `?aid=1988&challengeID=…` | `200`, **0 B** | gated |
| `/api/following/item_list/` | `?aid=1988&count=5&cursor=0` | **`400`**, 0 B | gated + requires session |
| `/api/inbox/notice_count/` | `?aid=1988` | **`400`**, 0 B | requires authenticated session |

**[F]** The gated set returns *silence*, not an explanatory error. **[A]** This is a deliberate
design: a client cannot distinguish "wrong parameters" from "missing attestation" from "no data",
which is a reliability problem for a native client and a design constraint for the UI (the client
must treat empty JSON as "unavailable", not as "empty feed").

---

## 5. Interfaces the SSR path provides instead

Because several API routes are gated, the HTML path is the working substitute for part of the
product:

| Need | API route | SSR substitute | Verified |
|---|---|---|---|
| For You items | `recommend/item_list` (gated) | `webapp.foryou.video.itemList` — 2 items with full media descriptors | **F** (E02) |
| User profile | `user/detail` (gated) | `webapp.user-detail.userInfo` — user + stats | **F** once (E03) |
| Explore categories | `explore/category_list` | `webapp.explore.categoryList` — 21 entries | **F** (E04) |
| Video metadata + media URLs | `item/detail` (gated) | item JSON inside feed SSR | **F** (E02/E20) |
| Search results | `search/general/full` (gated) | none | — |
| Profile video grid | `post/item_list` (gated) | none (`itemList` empty) | — |
| Comments | `comment/list` | *(API works; SSR not needed)* | **F** (E15) |

**[A]** This table is the practical heart of the V2 feasibility result: the anonymous client's
capability is the **union** of the unsigned API subset and the SSR data scopes, and that union
already covers playback, comments, profile metadata, and a feed sample.

---

## 6. Writes and authenticated actions

Bundle evidence only; **[U]** all of the following, and none were attempted:

`POST /api/commit/item/digg/` (like) · `POST /api/commit/follow/user/` (follow) ·
`POST /api/comment/publish/` (comment) · `POST /api/comment/digg/` (like a comment) ·
`POST /api/item/collect/` (favourite) · `POST /api/dislike/item/` (not interested) ·
`POST /api/user/block/` · `POST /api/report`.

**[A]** Every write requires an authenticated session with a valid CSRF token and, almost
certainly, attestation parameters. They were not exercised because (a) no authorised account
exists and (b) the mission forbids bypassing authentication or attestation.

---

## 7. Error and retry behaviour observed

| Signal | Observed | Client rule |
|---|---|---|
| `200` + 1,462 B HTML | WAF challenge, not content | detect by length/content-type mix; surface as challenge, never parse as data |
| `200` + 0 B JSON | gated route | treat as unavailable, not empty |
| `200` + `{"status_code":0}` with empty list | gated pagination | stop paginating, do not loop |
| `400` + 0 B | missing session/attestation | surface as "sign-in required" |
| `403` | `aweme/v1/play/` fallback URL | use the CDN `playAddr` instead |
| `206` | ranged media | normal; continue by range |

**[F]** `aweme/v1/play/` (the redirector in each variant's `UrlList[2]`) returned `403` for an
anonymous client, while the CDN URL (`UrlList[0]`) returned `206` (E19). **[A]** A native client
should prefer `UrlList[0]` and treat the redirector as browser-context-only.

---

## 8. Open questions

1. **[U]** Which exact parameter set unblocks `recommend/item_list` — `msToken`? `X-Bogus`?
   `X-Gnarly`? All three? (Deliberately not determined; determining it is the boundary.)
2. **[U]** Whether per-query suggestions live at another route in fewer-scanned bundles.
3. **[U]** Page-size maxima per route (only `count=5` and default were used, to stay polite).
4. **[U]** Whether the empty-body gate is volume-based, cookie-age-based, or purely
   parameter-based.
5. **[U]** `reply_style`, `extra`, `log_pb` semantics.
6. **[U]** Whether comments remain open at higher cursors / older items (rate behaviour unknown).

# Previous Research Critique (V1 → V2)

Date: 2026-12-14. Scope: audit of the V1 package (`FINAL_RESEARCH_REPORT.md`,
`API_CAPABILITY_MATRIX.md`, `TIKTOK_WEB_ARCHITECTURE.md`, `TIKTOK_NETWORK_RESEARCH.md`,
`AUTHENTICATION_ARCHITECTURE.md`, `PROPOSED_ARCHITECTURE.md`, `ADR-0001..0010`) against the V2
observations recorded in `README.md` §2 (evidence `E01`–`E26`).

V2 does not discard V1. V1 produced correct, useful engineering work: the OAuth loopback
prototype (p01), the storage/cache benchmarks (p02), the YUV→RGBA and hand-off measurements
(p03), the range-prefetch measurements (p04), the official-API evidence index, the legal clause
analysis, and most of the media-engine comparison. Those stand.

What V2 overturns is V1's **feasibility verdict**, because V1's verdict rested on three
premises that are now each falsified by direct observation.

---

## 1. The three falsified premises

### Premise A — "The web surface is closed: `/` and `/@tiktok` return the WAF shell, so there is nothing to read."

V1 (the superseded V1 report, §Q5; `TIKTOK_WEB_ARCHITECTURE.md` lines 16–18) recorded:

> `GET https://www.tiktok.com/` → `200`, **1,462-byte** HTML shell … `GET https://www.tiktok.com/@tiktok`
> → same 1,462-byte challenge shell … "Challenge is not route-specific".

**V2 observation (E02, E03, E04).** Route *is* decisive, and V1 sampled too narrowly:

| Route | V1 | V2 (2026-12-14) |
|---|---|---|
| `/` | shell | shell (confirmed, both UAs) |
| `/@tiktok` | shell | **414,891 B full SSR once** (E03), then shell |
| `/@tiktok/video/<id>` | not tested | shell, 3/3 (E01) |
| `/foryou` | not tested | **457–461 KB full SSR, 4/4** (E02) |
| `/explore`, `/search?q=cat`, `/tag/cat`, `/discover`, `/music/…` | not tested | **~400 KB full SSR each** (E04) |
| `/player/v1/<id>` | 38,790 B, no media | 38,794 B, no media (confirmed, E05) |
| `oembed` | 200 JSON | 200 JSON, 542 B (confirmed, E06) |

So V1's sample of *one* challenged route plus the root was generalised into "the web surface is
closed". In fact most read routes are served as full SSR; the root is a special case (it is the
SEO/login gateway), and video-detail routes are a special case (challenged). `/@tiktok` is
**intermittently** challenged — V1 caught a denied sample, V2 caught both a granted and a denied
sample on the same URL.

**Correction:** the WAF is **route- and rate-sensitive, not absolute**. V1's conclusion "nothing
to read" is false.

### Premise B — "Media URLs are minted at runtime behind signed requests; the SSR HTML has no `playAddr`."

V1 (the superseded V1 report, §Q2):

> The web player's SSR page contains no `playAddr`, `bitrateInfo`, or `<video>`; media URLs are
> minted at runtime behind signed requests.

That sentence is true of `/player/v1` and false of the web app itself.

**V2 observation (E02, E20, E19).** The `/foryou` SSR hydration island contains
`webapp.foryou.video.itemList`, with two complete item objects. Each item has:

* `video.playAddr`, `video.downloadAddr`, `video.cover`, `video.originCover`,
  `video.dynamicCover`, `video.zoomCover{240,480,720,960}`;
* `video.bitrateInfo[]` with **4** representations: `h264 576×1024 3.15 Mbps`,
  `h265 1080×1920 1.93 Mbps`, `h265 720×1280 0.95 Mbps`, `h265 576×1024 0.67 Mbps`,
  each with `CodecType`, `Format: mp4`, `Bitrate`, `DataSize`, `UrlKey`, `FileHash`,
  and a `UrlList` (CDN URL + `aweme/v1/play` fallback);
* `author{…, secUid}`, `music{playUrl, …}`, `challenges[]`, `stats`, `statsV2`,
  `textExtra`, `authorStats`, `claInfo` (captions), `volumeInfo` (loudness/peak),
  `subtitleInfos` (WebVTT).

And the CDN URL is directly fetchable: HTTP **206**, `video/mp4`, `Accept-Ranges: bytes`,
`Content-Range: bytes 0-2047/2388703`, bytes begin `ftyp isom … avc1 mp41` — i.e. a ranged,
progressive MP4 with no cookie, no signature computation, no browser (E19).

**Correction:** media URLs are **not** minted behind signed requests for the anonymous sample;
they are embedded in the HTML and served by a CDN that honours HTTP Range. V1's "no media URL"
statement was a route-specific observation wrongly generalised.

### Premise C — "There is no unsigned read path: API calls without signatures return zero-length bodies."

V1 (the superseded V1 report, §Q5) recorded `/api/item/detail/` and `/api/user/detail/` as
`200` with zero-length bodies. V2 reproduces that exactly (E18) — but V1 tested only those two
routes.

**V2 observation (E15, E16, E17).** With anonymous cookies from a single `/foryou` page load
(`ttwid`, `tt_csrf_token`, `tt_chain_token`), and **also with no cookies at all**:

* `/api/comment/list/?aid=1988&aweme_id=…&count=5&cursor=0` → `200`, **20,914 B**,
  `total: 2424`, `has_more: 1`, five full comment objects with `text`, `digg_count`,
  `create_time`, `reply_comment_total`, `thread_id`, and a 31-field `user` object.
  Repeated 2/2; pagination with `cursor=5` returns different comments.
* `/api/comment/list/reply/?…&comment_id=…` → `200`, **19,091 B**, five replies with
  `reply_id` / `reply_to_reply_id` (threading).
* `/api/search/suggest/guide/?aid=1988&keyword=cat` → `200`, 846–885 B, ten
  `{word, group_id}` entries.

Meanwhile `item/detail/`, `user/detail/`, `recommend/item_list/`, `search/general/full/`,
`post/item_list/`, `music/item_list/`, `challenge/item_list/` all return empty or
`{"status_code":0}`, and `following/item_list/`, `inbox/notice_count/` return `400` (E18).

**Correction:** the unsigned read surface is **not** uniformly closed. It is **per-route**:
comment threads and replies are open; the feed, search results, profile post lists and item
detail are not.

---

## 2. What V1 got right

These V1 findings survived re-verification and are carried into V2:

1. **`/` is the WAF shell, and UA does not change it.** Confirmed with a client UA and a Chrome
   UA, both 1,462 B (E01).
2. **`/player/v1/<id>` is an embed shell with no media.** Confirmed: 38,794 B, zero `playAddr`
   (E05).
3. **oEmbed is a working, unsigning, unauthenticated JSON endpoint.** Confirmed, 542 B (E06).
4. **`item/detail/` and `user/detail/` return empty bodies without signatures.** Confirmed (E18).
5. **The WAF stub is HTTP `200`, not `403`.** Confirmed, and this matters: naive clients will
   treat a challenge page as success. V2 adds: the stub is **1,462 B always**, with a per-request
   `#cs` challenge blob, so byte length is the reliable detector (E01).
6. **The official Display API exposes no feed/search/comment/media surface.** Not re-tested (no
   developer credentials); V1's page-level evidence is retained as `[X]`/`[F]` per its own
   markers. V2 changes nothing here, and this is *still irrelevant to technical feasibility* —
   which is exactly V1's central error.
7. **Undocumented interfaces exist and are the only path to the product.** Correct, and now
   demonstrated rather than asserted.
8. **Legal analysis of the Developer Terms.** The clause readings (III.3(a)/(g)/(h)/(m)/(p)/(r))
   remain the best available analysis; V2 adds the distinction between *developer-terms* limits
   and *consumer-terms* limits in `LEGAL_AND_COMPLIANCE.md` §4.
9. **ytm-rs licence is GPL-3.0-only; ideas reusable, code not.** Confirmed from `Cargo.toml` (E23).
10. **Media-engine comparison and p03/p04 measurements.** Still valid; V2 only adds that the
    *source* of bytes is better than V1 believed (ranged MP4, so a simple fetcher suffices).

---

## 3. Where V1 confused "no official API" with "technically impossible"

This is the structural error V2 exists to correct. V1's §Q3 answer was:

> **Answer: No. BLOCKED, for every one of those surfaces.**
> `[F]` No endpoint exists: the Display API has three endpoints… `[F]` The web equivalents are
> behind the WAF and runtime signing.

Two different propositions are welded together:

* **Proposition 1 (API availability):** the *official, supported* API has no such endpoint. **True.**
* **Proposition 2 (technical possibility):** no independent client can obtain such data. **False**,
  and not entailed by Proposition 1.

V2 demonstrates Proposition 2 is false for several surfaces by direct observation. The correct
statement is narrower and more useful:

> The official API does not expose these surfaces. Independent clients can reach *some* of them
> through the web data plane, *some* only past an attestation layer, and *some* not at all — and
> each case carries a separate legal question.

V1 also let the legal clause III.3(p) ("compete with or replicate") do double duty as a
*technical* verdict. Legality is a permission question; it cannot make a request that returns
20 KB of JSON "impossible". V2 keeps the two columns separate by construction (see
`TECHNICAL_FEASIBILITY_MATRIX.md` §2).

---

## 4. Observation vs assumption in V1

| V1 claim | Kind | V2 verdict |
|---|---|---|
| `/` returns a 1,462-byte WAF shell with/without UA | observation | **confirmed** |
| "Challenge is not route-specific" | assumption from one route | **falsified** (E02/E03/E04) |
| "The web player's SSR page contains no `playAddr`" | observation on `/player/v1` only | **true only for that route**; falsified for `/foryou` (E02/E20) |
| "Media URLs are minted at runtime behind signed requests" | inference | **falsified** (E19) |
| "The web equivalents are behind the WAF and runtime signing" (all surfaces) | generalisation | **partly falsified** (E15/E16/E17) |
| "No endpoint exists" ⇒ "BLOCKED" for For You, Following, Search, Hashtags, Sounds, Comments | conflation | **reclassified** per row in `TECHNICAL_FEASIBILITY_MATRIX.md` |
| "3.5 Adaptive bitrate: no variants are exposed. Nothing to select." | assumption | **falsified**: 4 variants with codec/bitrate/size (E20) |
| "3.6 Captions: not in the Video Object" (API) | observation | true for API; **web items carry WebVTT caption URLs** (E20) |
| Web stack is "React 18 SSR + WAF + runtime signing" | partially observed | **confirmed and extended**: Akamai + serverless SSR gateway (`x-gw-dst-psm: serverless.tiktok.desktop`), hydration island, 169 chunks, 203 routes (E07–E14) |
| Login requires a webview or broker; cookie harvesting is the transferable pattern | observation of ytm-rs | **confirmed** (E23; `src/login.rs`) |

---

## 5. Areas V1 never investigated deeply enough

1. **Per-route WAF behaviour.** V1 never varied the route. V2 shows the grant/deny is per-route
   and time-varying (E02 vs E03).
2. **The hydration island.** V1 did not parse `__UNIVERSAL_DATA_FOR_REHYDRATION__`. It is the
   single richest client-side data source for an independent client (E07–E10).
3. **The bundle surface.** V1 did not enumerate routes from public bundles. V2 found 203 `/api/…`
   paths in nine public files (E13), which converts "we guess there is an API" into a route
   inventory.
4. **Which API routes are unsigned.** V1 tested two. V2 tested twelve, and found a real open
   subset (E15–E18).
5. **The signing layer's isolation.** V1 treated "runtime signing" as monolithic. V2 shows it is
   a **separate script** (`webmssdk.js`, 247,930 B) referenced by the page, with `secsdk`
   import-map entries, and that the application bundle contains **no** signing code (E12). That
   is an architectural fact with real consequences: the boundary between "app" and "attestation"
   is a module boundary, not a page boundary.
6. **CAPTCHA provider inventory.** V1 said "CAPTCHA". V2 finds eight regional `captcha-*` chunks
   plus CSP entries for Arkose Labs, hCaptcha and reCAPTCHA (E11, E14).
7. **Native media feasibility given the actual container.** V1 studied rendering (p03) but
   assumed a streaming/DRM problem. The real object is a plain ranged MP4 with h264 and h265
   variants, which changes the engineering conclusion (E19/E20).
8. **ytm-rs's actual video path.** V1 leaned on libmpv. ytm-rs, the reference project, decodes
   H.264 in-process with `openh264` and a hand-written ISO-BMFF parser (E24) — a pattern that
   fits TikTok's MP4 delivery better than a libmpv dependency, and contradicts V1's framing that
   libmpv was the natural choice.

---

## 6. New evidence that changes the verdict

| New evidence | Effect on feasibility |
|---|---|
| `/foryou` SSR with 2 complete items (E02) | For You **sample** moves from BLOCKED to FEASIBLE (non-personalised, 2 items, no pagination) |
| `playAddr` 206 + Range (E19) | Native playback moves from BLOCKED to **FEASIBLE** |
| `bitrateInfo[4]` h264/h265 (E20) | Quality selection moves from "nothing to select" to FEASIBLE WITH LIMITATIONS (h264 only unless an HEVC decoder is added) |
| Comments + replies unsigned (E15/E16) | Comments and Replies move from BLOCKED to **FEASIBLE** |
| Suggest endpoint unsigned (E17) | Search suggestions move from BLOCKED to FEASIBLE WITH LIMITATIONS (default/trending list; query-specific suggestions unverified) |
| Profile SSR once with full user object (E03) | User profiles move from BLOCKED to FEASIBLE WITH LIMITATIONS (metadata yes; video grid requires signed route) |
| 203 routes enumerated (E13) | Search results, user post lists, feed pagination become **ACCESS-CONTROLLED**, not "nonexistent" |
| WAF intermittency (E01 vs E03) | Reliability becomes a first-class design constraint, not a binary blocker |
| Signing isolated in `webmssdk.js` (E12) | The gap is one identifiable component; the rest of the client is ordinary engineering |

---

## 7. Residual V1 conclusions that V2 still endorses

* **No in-app account features without either a user-authorised browser flow or a broker.** Still
  correct for *OAuth*; V2 adds that the web session (`ttwid`/cookies) is a *different* mechanism
  with different legal exposure (`AUTHENTICATION_AND_SESSION.md`).
* **Cookie harvesting from a webview works technically and is legally risky.** Confirmed pattern
  in ytm-rs (`src/login.rs`); V2 keeps it out of the default architecture
  (`SECURITY_RESEARCH.md` §5, `ADR-0014`).
* **Do not build CAPTCHA/WAF circumvention.** Unchanged and restated as an architectural
  invariant (`ACCESS_CONTROL_AND_LIMITATIONS.md` §9).
* **ytm-rs is a design reference, not a source to copy.** GPL-3.0-only; unchanged.

---

## 8. Verdict

V1's engineering was sound and its *observations* were mostly accurate; its **generalisation from
a one-route sample** and its **conflation of API absence with technical impossibility** produced a
wrong product verdict. V2's position:

* the product is **not** impossible;
* **eight of the 25 capability rows** are implementable **today** without any attestation (feed
  sample, playback, comments, replies, link/oEmbed sharing, navigation, anonymous session, item
  details for sampled items);
* **four more** are implementable with limitations;
* the remaining set is concentrated behind one **access-control boundary** (signed request
  parameters produced by `webmssdk`), plus the separate question of an authenticated session;
* two rows are unverified, and **none is technically impossible**;
* legality remains a distinct, unresolved column that must be answered by counsel, not by
  engineering.

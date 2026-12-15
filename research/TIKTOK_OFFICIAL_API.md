# TikTok Official API — Capability Reference

> **V1 evidence — still valid.** This documents the vendor-permissioned surface only. It does **not**
> define the client's scope or feasibility; that is `TECHNICAL_FEASIBILITY_MATRIX.md` (V2) and
> `API_CAPABILITY_MATRIX.md` (V2).

**Observed:** 2026-12-14. All URLs fetched on that date; "Last updated" values are TikTok's own.
**Evidence rule:** every claim below is tagged `[F]` verified fact (quoted/observed), `[H]`
hypothesis, `[A]` assumption, `[U]` unresolved. Confidence: H/M/L.

---

## 1. Product map

TikTok for Developers exposes several *unrelated* products. A desktop client is affected by all
of them, so they are enumerated rather than merged.

| Product | What it gives | Auth | Relevant to a desktop client? |
|---|---|---|---|
| **Login Kit** (Web / Desktop / iOS / Android) | OAuth 2.0 authorization code + PKCE | — | Yes (Desktop flow exists) |
| **Display API** | `/v2/user/info/`, `/v2/video/list/`, `/v2/video/query/` | user token, `user.info.basic`, `video.list` | Yes — the only content API available |
| **Embed Player** | iframe player + postMessage control | none | Yes, but requires a web engine |
| **Content Posting API** | upload/init video, publish | user token, `video.publish`/`video.upload` | Optional (creator features) |
| **Share Kit** | share sheet into TikTok | none | Marginal on desktop |
| **Data Portability API** | user-requested export of their own data | separate process | Niche; the only surface explicitly exempt from the "don't replicate" clause |
| **Research API** | bulk public data for approved researchers | client token | No (eligibility: non-profit/academic) |
| **Commercial Content API** | EU DSA ad library | client token | No |

`[F]` Source: navigation of `https://developers.tiktok.com/docs/en/welcome` and product footer,
fetched 2026-12-14.

---

## 2. Login Kit — Desktop

**Source:** `https://developers.tiktok.com/docs/en/login-kit-desktop` — *Last updated November 26, 2026*.

### 2.1 Redirect URI rules `[F]`

> - A maximum of 10 URIs is supported.
> - The length of each URI must be fewer than 512 characters.
> - URIs must be absolute and begin with `https` or `http`.
> - URIs must be static. Parameters or fragment CANNOT be appended to the URI.
> - Only `localhost` or loopback IP `127.0.0.1` are allowed host names in URI.
> - URIs must have a port number, and wildcard port number (`*`) is supported.
> - Examples: `http://localhost:3455/callback/`, `http://127.0.0.1:*/callback/`,
>   `https://127.0.0.1:3455/callback/`

Implications: a desktop app **can** own the callback natively (no webview needed for the
redirect), but the path is fixed at registration and an ephemeral port is legal only via the
wildcard. `[F]` + prototype p01 confirms the mechanics work.

### 2.2 PKCE `[F]`

> "You must use hex encoding of SHA256 to generate the code challenge from the code verifier."
> `code_challenge_method` is always `S256`; verifier is 43–128 unreserved characters.

This diverges from RFC 7636 §4.2 (base64url). p01 emits both and shows they are 43 vs 64 chars
of the same digest. **Send hex to TikTok.**

### 2.3 Authorization request `[F]`

```
GET https://www.tiktok.com/v2/auth/authorize/
  ?client_key=<client_key>
  &response_type=code
  &scope=<comma-separated>
  &redirect_uri=<registered uri>
  &state=<csrf token>
  &code_challenge=<hex sha256(verifier)>
  &code_challenge_method=S256
```

The doc states the authorization page "can only be accessed through HTTPS".

### 2.4 Callback parameters `[F]`

`code`, `scopes`, `state`, `error`, `error_description`. An `error` means "the current user is
not eligible for using third-party login or authorization" — a case a client must handle
gracefully rather than treat as a bug.

### 2.5 Token exchange — the blocker `[F]`

**Source:** `https://developers.tiktok.com/docs/en/oauth-get-a-user-access-token` — *Last updated November 30, 2026*.

```
POST https://open.tiktokapis.com/v2/oauth/token/
Content-Type: application/x-www-form-urlencoded

client_key, client_secret, code, grant_type=authorization_code,
redirect_uri, code_verifier (desktop/mobile: required)
```

Response: `access_token`, `expires_in`, `refresh_token`, `refresh_expires_in`, `open_id`,
`scope`, `token_type`.

**Source:** `https://developers.tiktok.com/docs/en/login-kit-manage-user-access-tokens` — *2026-11-30*:

> "Call the token endpoints from your server, not from client-side code. Each request includes
> your client secret, which must never be exposed to users."

Lifetimes `[F]`: access **2 h**, refresh **180 days**; refresh tokens **rotate** — the returned
`refresh_token` replaces the sent one, and reusing a replaced token fails the flow and forces
re-authorization.

**Consequence `[F]`:** a distributed desktop binary that embeds `client_secret` violates the
documented security model and can be trivially extracted. The desktop flow is therefore
*architecturally* a "desktop app + vendor-operated token service", not a pure client. This is the
single most important finding for `AUTHENTICATION_ARCHITECTURE.md`.

---

## 3. Display API

**Sources:** `.../display-api-overview`, `.../display-api-get-started`,
`.../tiktok-api-v2-get-user-info`, `.../tiktok-api-v2-video-list`,
`.../tiktok-api-v2-video-query`, `.../tiktok-api-v2-video-object` — all *Last updated
November 26, 2026*.

### 3.1 Endpoints `[F]`

| Endpoint | Method | Scope | Purpose |
|---|---|---|---|
| `https://open.tiktokapis.com/v2/user/info/` | GET | `user.info.basic` | profile: `open_id`, `union_id`, `avatar_url`, `display_name`, `bio_description`, `profile_deep_link`, `is_verified`, follower/following/likes counts |
| `https://open.tiktokapis.com/v2/video/list/` | POST | `video.list` | a user's **public** videos, newest first |
| `https://open.tiktokapis.com/v2/video/query/` | POST | `video.list` | metadata for specific `video_ids` |

All take `?fields=` for sparse field selection and `Authorization: Bearer <access_token>`.

### 3.2 Pagination `[F]`

`/v2/video/list/` body: `cursor` (int64, **UTC Unix ms**; may be a custom timestamp to fetch
videos *before* it), `max_count` (default 10, **max 20**). Response: `videos[]`, `cursor`,
`has_more`.

### 3.3 Video Object `[F]`

`id` (a.k.a. `item_id`), `create_time` (UTC s), `cover_image_url`, `share_url`,
`video_description` (≤150), `duration` (s), `height`, `width`, `title` (≤150), `embed_html`,
`embed_link`, `like_count`, `comment_count`, `share_count`, `view_count`, `is_aigc`.

> `cover_image_url`: "A CDN link for the video's cover image. The image is static. Due to our
> trust and safety policies, the link has a **TTL of 6 hours.**"

**There is no media URL, no manifest, no segment list, no DRM information, and no playback
token in the Video Object.** This is the central fact of the entire research project: the
official API describes videos but does not deliver them.

### 3.4 What the docs tell you to do with a video `[F]`

From `display-api-get-started`:

> "3. Use the URLs in `embed_link` to open webviews and display videos as needed."

> "5. Open a web view with the url `embed_link` to consume the video on user clicks."

So the documented playback path for Display API data is **a web view pointed at TikTok's own
player**. There is no documented native playback path. Native decoding of TikTok-hosted media is
not offered at any tier described in these documents.

### 3.5 Rate limits `[F]`

**Source:** `.../tiktok-api-v2-rate-limit` — *2026-11-30*.

| API | Limit |
|---|---|
| `/v2/user/info/` | 600 |
| `/v2/video/query/` | 600 |
| `/v2/video/list/` | 600 |

One-minute sliding window; over-limit → HTTP `429` with `rate_limit_exceeded`. Higher limits
require a support request.

### 3.6 Design consequences `[F]`

* 20 videos per call × 600 calls/min = 12,000 video records/min theoretical ceiling **per app**
  (not per user). For a single-user desktop app this is ample; the binding constraint is that
  `/video/list/` only ever returns **the authorizing user's own public videos**.
* `cover_image_url` TTL 6 h means thumbnails **must be cached** and re-resolved via
  `/v2/video/query/` after expiry (the docs say exactly this).
* There is no search, no hashtag, no sound, no comment, no following-feed endpoint in the
  Display API. `[F]` by absence across the reference index.

---

## 4. Embed Player

**Source:** `https://developers.tiktok.com/docs/en/embed-player` — *Last updated December 7, 2026*.

`[F]` Facts:

* URL shape: `https://www.tiktok.com/player/v1/{post_id}`; playlists via
  `?playlist={id2},{id3}` (≤20 unique posts) or `?listType=playlist&list={playlist_id}`.
* Customisation query params: `controls`, `progress_bar`, `play_button`, `volume_control`,
  `fullscreen_button`, `timestamp`, `loop`, `autoplay`, `music_info`, `description`, `rel`,
  `native_context_menu`, `closed_caption`, `force_muted`, `index`.
* Host→player messages via `postMessage`: `play`, `pause`, `seekTo`, `mute`, `unMute`,
  `navigateTo`; envelope `{type, value, 'x-tiktok-player': true}`.
* Player→host: `onPlayerReady`, `onStateChange` (−1 init, 0 ended, 1 playing, 2 paused,
  3 buffering), `onCurrentTime`, `onMute`, `onVolumeChange`, `onImageChange`,
  `onPlayerError` (1001 INVALID_VIDEO, 2001 SERVER_ERROR, 3001 PLAYBACK_ERROR,
  3002 AUTOPLAY_ERROR), `onError` deprecated.
* Usage limits: per-domain throttling, "may become temporarily unavailable", auto-recovers.

`[H]` Implications (M): the embed player is a complete playback product with a documented
control surface — everything a native client would want except pixels in its own texture. The
per-domain usage limit means a client that rapidly advances through hundreds of posts in one
domain could be throttled, which is precisely the "For You scroll" access pattern.

**Constraint from the brief `[F]`:** using a web view for playback is explicitly forbidden as a
workaround in this project. The Embed Player therefore documents what is *possible* but is not
the chosen implementation (`RUST_CLIENT_ARCHITECTURE.md`; V1 report Q2).

---

## 5. Content Posting API (summary)

`[F]` It exists as a separate product with `video.publish` / `video.upload` scopes and a
multi-step init/upload/publish flow, tied to the authorizing user's account and subject to app
review. It is irrelevant to a *viewer* client and only matters if TikTok-RS ever posts.
Detailed endpoint shapes were not transcribed here because they do not affect any decision in
this research; treat as `[U]` until a posting feature is funded.

---

## 6. App review, guidelines, and eligibility

**Source:** `https://developers.tiktok.com/docs/en/app-review-guidelines` — *2026-11-30*.

`[F]` Verbatim constraints that shape the product:

* "Apps must not be for private or personal use."
* "Apps that are still in development or testing will not be approved."
* A **valid, externally facing website** is required; it "cannot be a landing page or login
  page"; Privacy Policy and ToS links must be visible without opening a menu.
* At least one demo video of the complete end-to-end flow (max 5 × 50 MB) is required; first-time
  apps must demo in the sandbox.
* "Your app must be published in the Apple App Store" (iOS) / "Google Play Store" (Android).
  **No desktop-specific distribution requirement is stated** — a Windows/macOS/Linux binary has
  no analogous store rule in this document. `[F]` by absence; `[U]` whether a desktop build is
  accepted without store distribution.

`[H]` (M) A hobby/personal TikTok client cannot pass review: the "no private or personal use"
rule plus the website/demo requirements make app review a gate on the *product*, not just the
API key. This is independent of any technical feasibility.

---

## 7. Developer Terms of Service — clauses that bound the design

**Source:** `https://www.tiktok.com/legal/page/global/tik-tok-developer-terms-of-service/en`,
*Last modified: Dec 26, 2025*, fetched 2026-12-14.

Verbatim, clause III.3:

* **(a)** "distribute, license, transfer, directly or indirectly sell, rent, syndicate, lend,
  copy, modify, **reverse engineer, decompile, or otherwise alter**, in whole or in part, the
  TikTok Developer Services, or TikTok Services or any derivative works thereof"
* **(g)** "exceeds reasonable request volume, constitutes excessive or abusive usage"
* **(m)** "**bypass, circumvent or attempt to bypass or circumvent any measures** we may use to
  prevent or restrict access to the TikTok Developer Services or TikTok Services"
* **(p)** "**use the TikTok Developer Services or TikTok Information to compete with or replicate
  any TikTok Services.** (This restriction will not apply to Developer's use of the Data
  Portability API)"
* **(r)** "use TikTok Developer Services or TikTok Services in any manner that is not expressly
  authorized under these Developer Terms"

Also `[F]`: III.1 requires app review before distribution and resubmission after changes; II.1
limits use of TikTok Information to "developing, maintaining, and supporting your Applications".

**Reading `[F]`/`[H]`:** a client that signs web requests to fetch the For You feed is (i) using
undocumented interfaces, (ii) circumventing access measures, and (iii) replicating a TikTok
Service. Each of (a), (m), (p), (r) is independently sufficient to make it a breach. This is not
a grey area in the text; the only open question is enforcement.

---

## 8. Data Portability API and Research API

`[F]` Data Portability is a user-initiated export of *their own* data, delivered to a
developer-registered destination; clause III.3(p) explicitly exempts it. It does not provide a
feed or playback.

`[F]` Research API is for approved non-profit/academic researchers, with its own application and
query limits, and returns public metadata — not media and not a personalized feed.

---

## 9. Complete list of what the official surface does **not** provide

`[F]` by absence across every reference page fetched on 2026-12-14:

1. **For You / Following feed** — no endpoint.
2. **Search** (videos, users, hashtags, sounds) — no endpoint.
3. **Trending / discover** — no endpoint.
4. **Comments** (read or write) — no endpoint.
5. **Direct messages** — no endpoint.
6. **Playback media URLs / manifests / DRM licences** — none in any response.
7. **Other users' videos** — `/video/list/` is scoped to the token's own user.
8. **Webhooks for new videos of followed accounts** — webhooks exist for the app's own events,
   not for third-party content.
9. **A native desktop playback licence** — the documented path is a web view + `embed_link`.

Items 1–3 and 6 are what a "TikTok desktop client" is normally understood to mean. This is why
the V2 package separates *technical feasibility* from *API availability and legality*
(`FINAL_RESEARCH_REPORT.md` §2).

---

## 10. Evidence index

| Claim area | URL | TikTok "Last updated" |
|---|---|---|
| Desktop redirect/PKCE | `https://developers.tiktok.com/docs/en/login-kit-desktop` | 2026-11-26 |
| Token lifetimes/rotation/server-only | `https://developers.tiktok.com/docs/en/login-kit-manage-user-access-tokens` | 2026-11-30 |
| Token endpoint (client_secret) | `https://developers.tiktok.com/docs/en/oauth-get-a-user-access-token` | 2026-11-30 |
| Display API overview | `https://developers.tiktok.com/docs/en/display-api-overview` | 2026-11-26 |
| Display API get started (webview) | `https://developers.tiktok.com/docs/en/display-api-get-started` | 2026-11-26 |
| Video list / cursor / max_count | `https://developers.tiktok.com/docs/en/tiktok-api-v2-video-list` | 2026-11-26 |
| Video Object fields | `https://developers.tiktok.com/docs/en/tiktok-api-v2-video-object` | 2026-11-26 |
| Embed Player | `https://developers.tiktok.com/docs/en/embed-player` | 2026-12-07 |
| Rate limits | `https://developers.tiktok.com/docs/en/tiktok-api-v2-rate-limit` | 2026-11-30 |
| App review | `https://developers.tiktok.com/docs/en/app-review-guidelines` | 2026-11-30 |
| Developer ToS | `https://www.tiktok.com/legal/page/global/tik-tok-developer-terms-of-service/en` | 2025-12-26 |

All pages re-fetched 2026-12-14. TikTok renumbers these docs under `/docs/en/…`; the older
`/doc/…` paths redirect. Cite the `/docs/en/` form.

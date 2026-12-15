# TikTok Web Architecture

Investigated: 2026-12-14 (UTC). Method: plain HTTP GET, HTML/JSON island parsing, public static
bundle inspection. No account, no session, no signing, no challenge interaction.
Evidence ids refer to `README.md` §2.

---

## 1. Edge and rendering stack

Headers from a successful `/foryou` fetch (E14):

```
Server: TLB
X-Cache: TCP_MISS from a23-33-91-49.deploy.akamaitechnologies.com (AkamaiGHost/22.7.2.1)
X-Cache-Remote: TCP_MISS from a23-60-68-180.deploy.akamaitechnologies.com
X-Powered-By: Goofy Node
x-gw-dst-psm: serverless.tiktok.desktop
x-bytefaas-execution-duration: 258.16
x-bytefaas-request-id: 20261214193908D4267E53479FBB0E8B3C
tt-gateway-flag: v2
x-pumbaa-web-avail: 1
Server-Timing: cdn-cache; desc=MISS, edge; dur=33, origin; dur=292,inner; dur=280
Content-Type: text/html; charset=utf-8
Cache-Control: max-age=0, no-cache, no-store
```

**[F]** The document is produced per request by a **serverless React SSR gateway**
(`serverless.tiktok.desktop`, ByteFaaS, "Goofy Node") sitting behind two Akamai tiers; it is not
cached (`no-store`). **[A]** This explains route-dependent variance: the gateway has per-route
logic, so `/` can be a login/SEO landing while `/@user` is an SSR profile and `/foryou` is a
feed sample.

Relevant response headers for a native client:

| Header | Meaning for us |
|---|---|
| `tt-gateway-flag: v2` | gateway generation marker; informational |
| `x-pumbaa-web-avail: 1` | the "pumbaa" client-rule engine is active on this response |
| `x-tt-logid`, `x-tt-trace-id` | correlation ids; safe to log, useful for support |
| CSP (long, see `foryou_headers.json`) | enumerates the whole trust surface, incl. captcha and payment hosts |
| `Set-Cookie: ttwid=…; HttpOnly; Secure; SameSite=None` | anonymous identity, required for some routes |

The CSP is an architecture document in itself. It lists, among many others:
`client-api.arkoselabs.com`, `tx41v.arkoselabs.com`, `newassets.hcaptcha.com`,
`recaptcha.google.com`, `static.captchami.com`, `tiktok.captchami.com`,
`fp-tiktok.service.expressplay.com` / `wv-tiktok.service.expressplay.com` (DRM licence services),
`accounts.google.com`, `appleid.apple.com`, `www.facebook.com`, LINE, Kakao, PayPal, Braintree,
and `connect-src *`.

**[F]** Captcha providers are Arkose Labs, hCaptcha, reCAPTCHA and "captchami" (E14).
**[F]** DRM licence endpoints exist in CSP for premium content (ExpressPlay). **[U]** whether any
public feed item uses them — the sampled items did not (plain MP4).

---

## 2. The document: four layers

A successful HTML page contains, in order:

### 2.1 Boot JSON islands (`<script type="application/json" id=…>`)

Observed islands on `/foryou` (E07, E11):

| id | Size | Content |
|---|---|---|
| `tiktok-environment` | 962 B | `mssdk.js` URL, `region: sg-tiktok`, `reportDomain`, Slardar plugin hosts, Starling i18n CDN, TEA/Libra AB domains, `idc: my2`, `region: ALISG` |
| `pumbaa-rule` | 29,793 B | base64 client-rule config (cookie blockers, sampling rates, network intercept rules) |
| `tiktok-environment-webapp` | 891 B | duplicate of the environment block for the app |
| `script-manager` | 349 B | import map: `secsdk_sg`, `secsdk_va`, `secsdk_ttp` → `secsdk-lastest.umd.js` |
| `chunk-manifest` | 73,176 B | 169 named lazy chunks + `publicPath` |
| `api-domains` | 595 B | `rootApi`, `imApi`, `imFrontier` (wss), `webcastApi`, `libraWebSDK`, `tcc`, `locationApi`, `starling`, `tea` |
| `service-region` | 49 B | `vregion`, `vgeo` |
| `slardar-config` | 218 B | `bid: tiktok_webapp`, `release: 1.5.1.1636` |
| `__UNIVERSAL_DATA_FOR_REHYDRATION__` | 318,951 B | the application state (see §3) |

**[A]** The islands are the whole "pre-hydration contract": configuration, feature flags, i18n,
experiment assignment, the route's server-fetched data, and the anonymous identity material are
all handed to the client in HTML. For an independent native client, this is the highest-value
surface in the entire system, because it needs **no signing and no authentication**.

### 2.2 Telemetry and security scripts (before the app)

Order observed on `/@tiktok` (E12):

1. `tiktok_privacy_protection_framework/loader/1.0.0.968/index.js`
2. `secsdk_runtime_bundler_1104_ebc73ad6.js`
3. `tiktok-infra/csp/sdk-pre/slardar.web.pre.js`
4. `webmssdk/1.0.0.422/webmssdk.js` ← the attestation/signing VM
5. route prefetch (`user-prefetch.*.js` / `explore-prefetch.*.js`)
6. `builder-runtime`, `npm-rxjs`, `npm-react`, `npm-sigi`, `npm-dp-byted-tea-sdk-oversea`
7. `player.init`, `emotion.init`, `slardar`, `cache.tux`
8. `biz.shared.{kernel,safety,search,platform,growth}.init`, `atom.init`, `biz.common.lib`,
   `i18n`, `webapp-desktop` (main), then `async/*` chunks

**[F]** Signing is a **separate, earlier script**; the app bundle contains no `X-Bogus`,
`X-Gnarly`, `msToken`, `_signature` or `byted_acrawler` symbol (E12). `byted_acrawler` appears
once in the app bundle, only as a reference to the external SDK.

**[A]** Architecturally this is a clean separation of concerns: *application logic* lives in
`webapp-desktop` + 169 chunks; *anti-automation attestation* lives in `webmssdk`/`secsdk`. A
native reimplementation of the app layer does not need to touch the attestation layer's internals
— it needs to decide, separately, what it will do about it (`ACCESS_CONTROL_AND_LIMITATIONS.md`).

### 2.3 Application bundles

* **[F]** main bundle `webapp-desktop.60f77dfe.js` = **559,786 B** (E12).
* **[F]** 169 lazy chunks declared (E11). Representative names:
  `foryou`, `following`, `following-immersive-feed-layout`, `immersive-player`,
  `modules-video-detail-mode{,-photo,-side-banners,-fifa-download-popup}`,
  `comment-sidebar`, `comment-input`, `search`, `search-redesign`, `search-word-bar`,
  `subroutes-search-{video,user,live,photo}`, `user`, `user-card`, `user-secondary`,
  `challenge`, `music`, `explore`, `discover`, `tag-card-desc`, `action-bar`, `more-menu`,
  `download-video`, `item-list-cache`, `load-more-effect`, `feed-navigation-buttons`,
  `multi-account-controller`, `passkey-popup-side-effect-island`, `qrcode-react`,
  `oauth-spotify`, `report`, `messages`, `captcha-{ie,in,no1a,sg,ttp,ttp2,useastred,va}`.

**[A]** The chunk taxonomy is the feature map of the product, in TikTok's own naming: feed,
immersive player, video-detail modes, comments, search sub-routes, profile, challenge/sound,
collection/playlist, sharing/download, notifications, multi-account, passkeys, and eight
regional CAPTCHA variants. It corroborates the feature list in the mission and nothing in it is
a surprise; it is useful as a *checklist* for native equivalents.

### 2.4 Mount points

`<meta id="router-csr-document" content="unassigned">` plus an empty body: the SSR page ships
markup for SEO plus the hydration island; the React tree mounts over it. **[F]** The page's
`<title>` is generic ("TikTok - Make Your Day") even on a profile page — SEO titles are applied
client-side or per-route by the gateway.

---

## 3. Application state: `__UNIVERSAL_DATA_FOR_REHYDRATION__`

Shape (E07):

```
{ "__DEFAULT_SCOPE__": {
    "webapp.app-context": {…},        // identity + experiments + CSRF
    "webapp.biz-context": {…},        // configuration + domains + player tuning
    "webapp.i18n-translation": {…},   // 2,513 strings
    "seo.abtest": {…},                // experiment assignment for SEO
    "webapp.<route-scope>": {…},      // route data (see below)
    "webapp.a-b": {…}                 // bucket
} }
```

Route scopes observed per URL:

| Route | Data scope | Content |
|---|---|---|
| `/foryou` | `webapp.foryou.video` | `itemList[2]` complete video items (E02) |
| `/@tiktok` | `webapp.user-detail` | `userInfo.user` (39 fields), `stats`, `statsV2`, `itemList: []` (E03) |
| `/explore` | `webapp.explore.categoryList` | 21 categories `{Type, Name, Text}` (E04) |
| `/search?q=…` | *(none)* | only app/biz/i18n/a-b (E04) |
| `/tag/cat`, `/discover` | *(none)* | only app/biz/i18n/a-b (E04) |
| `/player/v1/<id>` | *(none)* | embed shell (E05) |

**[F]** So the SSR data scope exists for exactly two content routes in this sample: **feed** and
**profile**. Everything else is client-fetched after hydration.

### 3.1 `webapp.app-context` (E08)

```
language, region(VN), appId(1180), appType("t"), wid, webIdCreatedTime, odinId,
nonce, botType("others"), requestId, clusterRegion("ALL_SG"),
abTestVersion{versionName, parameters(556), abTestApp},
csrfToken, userAgent, encryptedWebid, host
```

Notes for a client author:

* `csrfToken` is **server-issued** for the anonymous session. It is not a secret to be forged; it
  is a value to be carried. **[F]** Any architecture that *fabricates* one is out of scope
  (`SECURITY_RESEARCH.md` §5).
* `botType: "others"` **[A]** indicates the gateway classified this request as neither a known
  bot nor a verified browser; the value is returned rather than rejected, which is consistent
  with the page being served.
* `abTestVersion.parameters` has **556** keys — the experiment surface is enormous, and UI
  behaviour differs by bucket. **[A]** A native client should not attempt to replicate
  experiments; it should pick a stable behaviour set.

### 3.2 `webapp.biz-context` (E09)

Contains the **domain map** (`rootApi: https://www.tiktok.com`, `imApi`, `imFrontier` websocket,
`webcastApi`, `starling`, `tea`, `libraWebSDK`, `tcc`, `locationApi`), plus:

* `bitrateConfig`: `bitrateLower 200000`, `bitrateUpper 2000000`, `mode: "buffer-info"`,
  sliding-window ABR parameters (`slidingWindowType: by_weight`, `weighted_median`);
* `xgplayerInitHost.group1/group2`: player bootstrap host list;
* `videoOrder.videoOrder`, `playbackNormalizePath.path`;
* `upliftModelInfo`: flags `perf_blur_background`, `preview_cover`, `default_auto_scroll`,
  `webapp_auto_dark_mode`, `video_detail_end_card`;
* `videoCoverSettings`, `hevcRobustness` (HEVC robustness test flags), `bitrateSelectorConfigs`;
* `cookieConsent`, `downloadLink`, `navList`, `interestList` (17 items), `hashedIP`.

**[F]** The client's own ABR is "buffer-info" driven with weighted median over a sliding window,
targeting 200 kbps–2 Mbps. **[A]** A native client can implement a simpler ABR and still match
observable behaviour, since the server hands out all variants up front.

---

## 4. Client-side architecture (inferred from bundles, not executed)

**[F]** from code structure:

* **Routing** is route-per-chunk (`subroutes-search-video`, `modules-video-detail-mode`,
  `following-immersive-feed-layout`), i.e. code-split by page, with a shared `builder-runtime`
  and `atom.init`.
* **State** is React 18 + `npm-sigi` (ByteDance's Sigi state container) + `npm-rxjs`; the
  hydration island is the initial store snapshot. `cache.tux` and `item-list-cache` indicate a
  client-side item cache separate from the network layer.
* **Data layer**: 203 `/api/…` route constants embedded in bundles (E13), grouped by feature;
  requests are issued through a shared wrapper that adds identity/attestation parameters.
* **Player**: `xgplayer` (ByteDance's player) initialised via `player.init`, fed by
  `player/v1` on embed and by the feed item's `playAddr`/`bitrateInfo` on the app.
* **i18n**: Starling, with the full string table shipped in the island (2,513 strings).
* **Telemetry**: Slardar (errors/perf), TEA/Libra (events/experiments), `pumbaa` rules.
* **Safety**: `biz.shared.safety.init` + dedicated `security` CSP endpoints.

**[U]** The exact request wrapper's parameter set, the order of retries, and the client's error
taxonomy are not determinable from static inspection alone.

---

## 5. Routing map observed

| Path | Behaviour | Evidence |
|---|---|---|
| `/` | WAF shell (1,462 B) | E01 |
| `/foryou` | SSR, 2-item feed sample | E02 |
| `/@<user>` | SSR profile, then WAF on repeat | E03, E01 |
| `/@<user>/video/<id>` | WAF shell 3/3 | E01 |
| `/explore` | SSR, categories only | E04 |
| `/search?q=` | SSR, no results data | E04 |
| `/tag/<tag>` | SSR, no data | E04 |
| `/discover` | SSR, no data | E04 |
| `/music/<slug>-<id>` | SSR, no data | E04 |
| `/player/v1/<id>` | embed shell | E05 |
| `/oembed?url=` | JSON | E06 |
| `/api/…` | JSON, per-route access rules | E15–E18 |
| `/robots.txt` | rules | E21 |

---

## 6. What remains unknown

1. **[U]** Why `/` is always challenged while `/foryou` is not. Hypotheses: root is a login/SEO
   landing with stricter bot policy; or `/` was hit first in each session before `ttwid` existed.
   Testable without bypass by ordering requests (`OPEN_QUESTIONS.md` Q1).
2. **[U]** The precise WAF grant/deny function (rate? path? cookie age? pointer to `#cs` blob?).
   V2 only establishes that it varies by route and over time.
3. **[U]** Whether profile SSR typically includes `itemList` for ordinary creators. `@tiktok`
   returned an empty list; only one successful profile capture exists.
4. **[U]** Whether `/search` results are ever SSR'd (e.g. for SEO bot UAs). Not tested, and
   testing UA-based differentials sits close to access-control probing; deliberately avoided.
5. **[U]** The server-side employment of `seo.abtest.parameters.seo_generic_exposure_capacity.count
   = 50` versus the 2 items actually returned.

---

## 7. Architectural conclusions

1. **TikTok Web is a normal SSR + hydration + REST application** with an unusually thick
   anti-automation layer. It is *not* an InnerTube-style opaque RPC protocol; there is no
   analogue of YouTube's protobuf `youtubei` envelope here.
2. **The data plane is JSON over HTTPS at `/api/…`**, with camelCase field names, `aid=1988` as
   the app id, and `cursor`/`count`/`has_more` pagination — all directly modellable in Rust with
   `serde`.
3. **The HTML is a first-class data source**, and for the anonymous client it is often the *only*
   one: feed items, profile objects, config, and i18n all arrive unsigned.
4. **The attestation layer is modular and separable.** Whatever a client does about it, the
   boundary is a specific script and a specific parameter set, not the whole application.
5. **Therefore the native client's shape is: HTML-island parser + JSON API client + range-based
   media fetcher + native UI.** That is a tractable Rust program, and it is the architecture
   pursued in `RUST_CLIENT_ARCHITECTURE.md`.

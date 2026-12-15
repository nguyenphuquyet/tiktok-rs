# Access Control and Limitations

Investigated: 2026-12-14. Purpose: document the mechanisms that stand between a native client and
the full TikTok Web experience, state exactly what each blocks, and draw the line this project
does not cross.

This document deliberately **does not** describe how to defeat any mechanism. Where a mechanism is
encountered, the research stops and records the barrier.

---

## 1. Barrier inventory

| # | Mechanism | Nature | Observed behaviour | Blocks |
|---|---|---|---|---|
| B1 | Edge WAF challenge (Slardar/WAF) | JS challenge, HTTP 200 | 1,462-B stub with `#wci`, `#cs`, `#rci`, `#rs`, `#place_hold`, `dd9808.js` | any route, intermittently |
| B2 | Request attestation (`webmssdk`/`secsdk`) | JS VM producing signed parameters | app bundles contain **no** signing code; gated routes return empty without it | feed pagination, search, item/user detail, post lists, writes |
| B3 | CAPTCHA | third-party challenge | CSP + 8 regional chunks for Arkose, hCaptcha, reCAPTCHA, captchami | actions after suspicion |
| B4 | Authentication | cookies + csrf + passkey/OAuth | `400` on session-scoped routes | following feed, notifications, writes |
| B5 | Rate/frequency control | server-side throttling | `/@tiktok` served once then challenged; `/foryou` served 4/4 | reliability of profile reads |
| B6 | DRM (ExpressPlay) | licence server | CSP hosts present; not observed on sampled items | premium/rental content **[U]** |
| B7 | Geo/age restrictions | server-side | `region: VN`, `age` gates in chunks; i18n `video_detail_location_restricted` | some content |

---

## 2. B1 — the WAF challenge

### 2.1 What was observed

* **[F]** HTTP **200**, `Content-Type: text/html`, **exactly 1,462 bytes**, body:

```html
<!DOCTYPE html><html lang="en"><head>
<link rel="icon" href="data:;base64,=" />
<script id="slardar-config" type="application/json">{ "slardarClient": "SlardarWAF",
  "sdkUrl": ".../slardar/fe/sdk-web/browser.sg.js", "bid": "slardar_us_waf",
  "pid": "js-44", "pluginPathPrefix": ".../plugins", "domain": "https://mon.tiktokv.com" }</script>
<script src=".../slardar/sdk-pre/browser.web.pre.js" crossorigin="anonymous"></script>
</head><body> Please wait...
<p id="wci" class="_wafchallengeid"></p>
<p id="cs" class="eyJ2Ijp7ImEiOiI…"></p>
<p id="rci" class="waforiginalreid"></p>
<p id="rs" class=""></p>
<p id="place_hold" class="support original referer"></p>
<p id="rs_id" class="44"></p>
<script tpye="text/javascript" src=".../obj/waf-aiso/dd9808.js"></script>
</body></html>
```

* **[F]** The `#cs` value is a base64 blob that **changes on every request** (three consecutive
  requests produced three different SHA-256 digests at the same 1,462-byte length).
* **[F]** The stub is returned for `/`, `/@tiktok/video/<id>` (3/3), `/@tiktok?lang=en`,
  a non-existent profile, and — after several profile reads — `/@tiktok` itself (3/3).
* **[F]** `/foryou` was never challenged in 4/4 requests; `/explore`, `/search?q=`, `/tag/cat`,
  `/discover`, `/music/…` were served in full.
* **[F]** UA does not change the outcome (client UA and Chrome UA both got the stub on `/`).
* **[A]** Grant/deny is therefore a server-side function of route, recent request history, and
  probably the `#cs` blob's continuation state — not of a client-settable header.

### 2.2 What it blocks

Nothing permanently, and everything intermittently. Specifically:

* `/` is effectively unavailable.
* Video-detail pages are unavailable (in this session, always).
* Profile reads are available but not reliably repeated.

### 2.3 What the client must do

1. Classify the response before parsing: `len == 1462 && content-type starts with text/html &&
   body contains "SlardarWAF"` → `ChallengeRequired`.
2. Surface it to the user as a distinct state ("TikTok asked this request to complete a browser
   check") with an option to open that URL in a real browser.
3. **Never** fetch `dd9808.js` and attempt to satisfy it, replay the `#cs` blob, or retry with
   mutated headers. All three are challenge circumvention.

---

## 3. B2 — request attestation

### 3.1 What was observed

* **[F]** `webmssdk/1.0.0.422/webmssdk.js`, **247,930 bytes**, is loaded by every SSR page before
  the app, and the page's `tiktok-environment` names its region/report domain (E11, E12).
* **[F]** `script-manager` provides an import map for `secsdk_sg`, `secsdk_va`, `secsdk_ttp`
  pointing at `secsdk-lastest.umd.js` (E12).
* **[F]** The application bundles contain **zero** occurrences of `X-Bogus`, `X-Gnarly`,
  `msToken`, `_signature`, `verifyFp`, or signature-producing code; `byted_acrawler` appears once
  as an external reference (E12).
* **[F]** Without any such parameters, the following returned empty/`400`:
  `recommend/item_list`, `search/general/full`, `post/item_list`, `item/detail`, `user/detail`,
  `music/item_list`, `challenge/item_list`, `following/item_list`, `inbox/notice_count` (E18).
* **[F]** Without any such parameters, these returned real data: `comment/list`,
  `comment/list/reply`, `search/suggest/guide` (E15–E17).

### 3.2 What it means

The attestation layer is a **separate program** (a JS VM) whose output is a set of request
parameters. The gate is **per-route**, not global. That is a precise, useful boundary: the client
gap is one identifiable component, not "the whole site".

### 3.3 External public research (not verified by this session)

Confidence **[X]** — reported by third parties, not reproduced here, and deliberately not
implemented:

* Multiple public write-ups describe `webmssdk.js` as an obfuscated bytecode VM (string-table
  decoder + substitution cipher + `O`-dispatch interpreter) that emits `X-Bogus` / `X-Gnarly` /
  `_signature`, with `msToken` issued per request. Sources: HackerNoon "What Happens When You
  Decompile TikTok's Web SDK?"; GitHub `notemrovsky/tiktok-reverse-engineering`,
  `justscrapeme/tiktok-web-reverse-engineering`, `carcabot/tiktok-xgnarly-decoded`,
  `JWally/dfp-redteam-tiktok-web`; HN thread 43747921.
* **[A]** Those sources also report that the parameters are validated together with `ttwid`,
  UA, and URL, i.e. they are *bound* to a client instance rather than being a static secret.

V2 treats this only as orientation for the size and nature of the barrier. **No algorithm, key,
table, or generator is reproduced, and none will be.**

---

## 4. B3 — CAPTCHA

**[F]** Evidence (E11, E14):

* eight regional lazy chunks: `captcha-ie`, `captcha-in`, `captcha-no1a`, `captcha-sg`,
  `captcha-ttp`, `captcha-ttp2`, `captcha-useastred`, `captcha-va`;
* CSP `script-src`/`frame-src`: `client-api.arkoselabs.com`, `tx41v.arkoselabs.com`
  (Arkose/FunCaptcha), `newassets.hcaptcha.com`/`js.hcaptcha.com` (hCaptcha),
  `recaptcha.google.com`/`www.google.com/recaptcha` (reCAPTCHA), `static.captchami.com`,
  `tiktok.captchami.com`.

**[A]** The provider is selected per region/risk, so a native client cannot hard-code one
integration. Correct behaviour: detect the challenge response, stop, and send the user to the
provider's page in a real **external** browser if they choose to complete it. Nothing is embedded,
solved, or relayed.

---

## 5. B4 — authentication

Covered in `AUTHENTICATION_AND_SESSION.md`. Summary for the barrier table: session cookies are
obtainable only by a user-driven browser flow; native credential forms, passkey assertion, and
session forging are all excluded. `400` responses on `following/item_list` and
`inbox/notice_count` are the observable signature of this barrier.

---

## 6. B5 — rate and frequency behaviour

**[F]** The only clear case: `/@tiktok` served full SSR on first contact in the session, then
returned the WAF stub 3/3 when retried within minutes, while `/foryou` returned full SSR 4/4 with
2-second spacing.

**[A]** Two readings are possible and not yet separated:

1. per-route quota (profile cheaper to challenge than feed), or
2. escalation after N total requests from the same `ttwid`/IP.

**[U]** Not resolved, because resolving it requires either many requests (impolite and
rate-limit-adjacent) or controlled `ttwid` rotation (which would be identity manipulation).

**Design consequence:** the client must be **cache-first** for profile reads and must never
depend on refetching a profile to render its own UI. This is a genuine architecture driver, not a
detail.

---

## 7. B6/B7 — DRM and regional restrictions

* **[F]** CSP contains `fp-tiktok.service.expressplay.com` and
  `wv-tiktok.service.expressplay.com` — a DRM licence service.
* **[F]** The two sampled items carried plain `format: mp4` URLs and none of the DRM flavour
  fields (`drm_type`, `play_auth`).
* **[A]** DRM applies to some catalogue (rentals/premium), and a client that meets such an item
  must fall back to "open on TikTok", not attempt a licence exchange.
* **[F]** Region is server-resolved (`region: VN`, `vregion: Singapore-Central`, `idc: my2`), and
  i18n contains `video_detail_location_restricted` — so location-gated items are a normal,
  expected state.

---

## 8. What is *not* an access control (avoid misclassification)

These were ordinary engineering constraints in V1 and remain so:

| Item | Why it is not an access control |
|---|---|
| 460 KB HTML per page | bandwidth/parse cost; cache and stream it |
| 203 routes | surface area; model the ones you use |
| `__UNIVERSAL_DATA_FOR_REHYDRATION__` size | parse one `<script>` by id |
| `bitrateInfo` with two codecs | decoder selection, not permission |
| `Accept-Ranges` MP4 | ordinary HTTP feature |
| i18n table size | ship it or fetch it |
| no official API endpoint | availability, not permission (V1's core error) |

---

## 9. The stop line (project invariant)

The client will **not**:

1. execute, reimplement, or emulate the WAF challenge or its continuation;
2. execute, unpack, deobfuscate or reimplement `webmssdk`/`secsdk` signature generation;
3. solve, proxy-solve, or farm out CAPTCHA;
4. forge `ttwid`, `msToken`, `csrfToken`, or any clearance token;
5. accept user passwords/passkey assertions/TOTP codes in its own UI;
6. harvest cookies from other applications or other users' sessions;
7. rotate identities/IPs/UA to avoid throttling;
8. implement retry strategies whose purpose is to defeat a rate limit.

These are enforced as review gates in `IMPLEMENTATION_ROADMAP.md` and as CI checks in
`SECURITY_RESEARCH.md` §5.

---

## 10. Honest impact assessment

| Feature area | Impact of barriers |
|---|---|
| Feed sample | none (verified) |
| Feed pagination | **complete** (B2) |
| Playback | none (verified) |
| Comments read | none (verified) |
| Comment write | **complete** (B2+B4) |
| Profile metadata | partial (B5 intermittency) |
| Profile video grid | **complete** (B2) |
| Search results | **complete** (B2) |
| Search suggestions | partial (default list works; per-query unverified) |
| Following feed | **complete** (B2+B4) |
| Likes/follows | **complete** (B2+B4) |
| Notifications | **complete** (B2+B4) |
| Navigation/routing | none (all page shells reachable) |
| Video details | partial (SSR items give full detail; other items need B2) |

**The single sentence:** of the 25 capability rows in `TECHNICAL_FEASIBILITY_MATRIX.md`, eight are
fully feasible today, four are feasible with limitations, eleven are behind the attestation
boundary (and, for writes, authentication), and two are unverified. **None is technically
impossible.**

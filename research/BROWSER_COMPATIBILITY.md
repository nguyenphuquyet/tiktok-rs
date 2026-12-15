# Browser Compatibility

Investigated: 2026-12-14. Question answered: **which browser-specific behaviours must a native
Rust client reproduce, and which are incidental?**

The short answer: the *data plane* needs almost no browser emulation — a cookie jar, HTTP/2,
gzip/brotli and a realistic UA are enough for everything verified in this session. The
*bootstrap plane* (WAF challenge, attestation SDK) does require JavaScript execution, and that is
where a native client stops by design.

---

## 1. What was actually required to get real data

A native HTTP client (`System.Net.HttpWebRequest` / `urllib`) with:

* `User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) … Chrome/131.0.0.0 Safari/537.36`
* `Accept-Language: en-US,en;q=0.9`
* a cookie jar (only meaningful for the first bootstrap request)
* no JS, no TLS spoofing, no header-order engineering

…successfully retrieved a 460 KB SSR page, parsed its hydration island, and then called
`/api/comment/list/` **with and without cookies** getting real JSON (E14, E15).

**[F]** Therefore: cookie handling + a plausible UA + normal HTTP/1.1-or-2 + content decoding is
sufficient for the verified surface. Everything else people attribute to "browser fingerprinting"
was **not** necessary for those routes.

---

## 2. Cookies

**[F]** A single `GET /foryou` sets three cookies (E14), all `HttpOnly`, `Secure`:

| Cookie | Attributes | Length | Role (observed/inferred) |
|---|---|---|---|
| `ttwid` | `Domain=.tiktok.com; Path=/; Expires=+1y; HttpOnly; Secure; SameSite=None` | 127 | anonymous device/browser identity; format `1%7C<base64url>%7C<epoch>%7C<hex>` |
| `tt_csrf_token` | `SameSite=Lax; Secure; HttpOnly` | 36 | CSRF token mirroring `app-context.csrfToken` |
| `tt_chain_token` | `Secure; HttpOnly` | 24 | chain/consent token, 6-month expiry |

Also present in the hydration island: `wid`, `odinId`, `webIdCreatedTime`,
`encryptedWebid: "1|<32 chars>|<epoch>|<4 hex>"` (E08). **[A]** `ttwid`, `wid` and
`encryptedWebid` describe the same anonymous identity in three encodings.

Practical rules for a native client:

1. Persist `ttwid` — it is the anonymous identity and its absence changes server behaviour.
2. Never synthesise or edit `ttwid`/`tt_csrf_token`/`encryptedWebid`; they are server-issued.
3. `SameSite=None` on `ttwid` means it is sent cross-site; a client that only talks to
   `www.tiktok.com` can treat it as first-party.
4. Cookie-less requests still worked for comments (E15) — so the client must **not** assume a
   cookie is mandatory just because it exists.

**[U]** Whether `msToken` is also delivered as a cookie (external research says it is issued per
request); it did **not** appear in `Set-Cookie` for `/foryou` in this session.

---

## 3. Headers

| Header | Needed? | Evidence |
|---|---|---|
| `User-Agent` (realistic desktop Chrome) | Yes for SSR routes; UA alone did not defeat WAF on `/` | E01, E02 |
| `Accept-Language` | Yes for i18n/region content (region resolved to VN, language `en`) | E08 |
| `Accept: text/html…` | Conventional; not proven necessary | — |
| `Referer` | Not needed for comment/suggest probes | E15–E17 |
| `Accept-Encoding` | Honoured (`Content-Encoding` present, chunked) | E14 |
| `Cookie` | Optional for comments; recommended for stability | E15 |
| `Sec-Fetch-*`, `sec-ch-ua` | Not sent by probes; not required for verified routes | — |
| `X-Bogus`/`X-Gnarly`/`msToken` | **Required by gated routes; not produced** | E18 |
| `x-tt-logid` (request side) | Not seen; response-only | E14 |

---

## 4. Request ordering

**[F]** The working sequence was: bootstrap HTML (`/foryou`) → capture cookies → data calls.
Calling `/api/comment/list/` directly with no prior page load also worked (E15), so ordering is
not universally required, but the bootstrap yields `csrfToken`, domains and the anonymous
identity, and is cheap.

**[A]** For write operations, ordering almost certainly matters (page → csrf → action), but this
was not tested and is not claimed.

---

## 5. Redirects and content negotiation

* **[F]** `aweme/v1/play/?…` returned **403** for a plain client; the CDN URL in the same
  `UrlList` returned `206` (E19). Rule: do not follow the redirector; use the CDN entry.
* **[F]** `oEmbed` returns `application/json` and an iframe HTML string (E06).
* **[F]** `/player/v1/<id>` returns an HTML shell that loads its own bundle — it is a product
  surface (embeddable player), not an API.
* **[U]** Whether `Accept`/`Range` negotiation can ever return HLS/DASH manifests. All observed
  variants are `format: mp4` (E20); no `.m3u8`/`.mpd` string appeared in any captured body or
  bundle.

---

## 6. Compression and transport

**[F]** Responses were `Content-Encoding`-coded (br/gzip negotiated by the probe stack) and
`Transfer-Encoding: chunked`, served by Akamai with `Vary: Accept-Encoding`.

**[A]** A Rust client should use `reqwest` with `gzip`+`brotli`, HTTP/2 enabled (ALPN), and
system roots or `rustls`+`webpki-roots`. **[U]** Whether TikTok's edge performs TLS-fingerprint
(JA3/JA4) classification; not tested, and deliberately not tested by spoofing.

---

## 7. Browser storage

**[U]** `localStorage`/`sessionStorage`/IndexedDB usage could not be inspected without executing
the app. From bundle names (`cache.tux`, `item-list-cache`, `multi-account-controller`) and the
`pumbaa-rule` cookie blockers, **[A]** the web app caches item lists client-side and keeps
per-account state; a native client needs its own equivalent (`RUST_CLIENT_ARCHITECTURE.md` §6)
but need not mirror the storage format.

---

## 8. Client-side initialisation and JavaScript

This is the decisive compatibility boundary.

| Layer | Needs JS? | Consequence for native client |
|---|---|---|
| HTML parse + hydration island | No | fully native |
| `/api/comment/list`, `suggest/guide` | No | fully native |
| CDN video fetch (Range) | No | fully native |
| WAF challenge (`#wci`, `dd9808.js`) | **Yes** | cannot pass without executing an access-control script → **stop** |
| `webmssdk` attestation parameters | **Yes** (VM) | gated routes unavailable → **stop** or user-assisted |
| CAPTCHA (Arkose/hCaptcha/reCAPTCHA) | **Yes** | present to the user, do not solve |
| Login UI (password, QR, passkey, OAuth) | **Yes** | present a real browser surface for the user |

**[F]** The chunk manifest contains eight regional `captcha-*` chunks and the CSP lists Arkose,
hCaptcha, reCAPTCHA and captchami (E11, E14). **[A]** Therefore any in-client CAPTCHA experience
must be a **real rendering of the provider's challenge**, not a reimplementation.

---

## 9. Device and platform requirements the web app assumes

From `biz-context` and bundles (E09, E11):

* `os: "windows"`, `isMobile: false`, `isAndroid/isIOS: false` (server-classified)
* `device-score-hardware` chunk → the app grades the device and may reduce effects
* `hevcRobustness`, `bitrateConfig`, `xgplayerInitHost` → the player expects MSE/`<video>`
* `webapp_auto_dark_mode`, `perf_blur_background` experiment flags → visual features are
  device-gated
* CSP `worker-src .../webapp-desktop/static/worker/` → Web Workers are used

**[A]** None of these are *requirements on our client*; they are requirements the web app places
on browsers. A native client replaces them with its own decoder, its own ABR, and its own
threading, and should simply **not** replicate experimental visual toggles.

---

## 10. Compatibility matrix for a native Rust client

| Requirement | Native approach | Status |
|---|---|---|
| Cookie persistence | `reqwest::cookie::Jar` + on-disk store, HttpOnly-aware | FEASIBLE |
| TLS + HTTP/2 | `reqwest`+`rustls` or native-tls | FEASIBLE |
| gzip/brotli | `reqwest` features | FEASIBLE |
| SSR HTML + island parsing | `scraper`/`html5ever` or a targeted regex over a known `<script id=…>` | FEASIBLE |
| JSON models | `serde` with `#[serde(default)]` everywhere (many optional keys) | FEASIBLE |
| Ranged MP4 fetch | `reqwest` + `Range`, resumable | FEASIBLE (verified 206) |
| Video decode | `openh264` (H.264) in-process, or libmpv | FEASIBLE |
| H.265 variants | need HEVC decoder (libmpv/ffmpeg/hardware) or stay on h264 | FEASIBLE WITH LIMITATIONS |
| WAF challenge | must **not** be automated; classify and stop | PROHIBITED (project policy) |
| Attestation parameters | must **not** be reimplemented | ACCESS-CONTROLLED |
| CAPTCHA | never solved or rendered in-app; user may use tiktok.com in a browser | PROHIBITED (project policy) |
| Password/QR/passkey login | user-performed in a real browser surface | ACCESS-CONTROLLED / UX |
| DRM content (ExpressPlay in CSP) | hot-path not observed; out of scope unless encountered | UNVERIFIED |

---

## 11. Conclusions

1. **"Replacing the browser" is not the hard part.** The verified surface needs no DOM, no
   layout engine, no JS engine, no `<video>` element, and no TLS spoofing.
2. **The browser is required only for the security boundary** — challenge, attestation, CAPTCHA,
   and login. Those are the only places where a native client must either stop or hand control to
   a real browser surface that the user drives.
3. **Do not build a fingerprint-spoofing layer.** It is both out of scope by the mission and
   unnecessary for everything that already works.
4. **The 1,462-byte rule** must be implemented as a first-class response classifier: it is the
   single most important compatibility behaviour of the whole system, because it is an HTTP 200
   that is not content.

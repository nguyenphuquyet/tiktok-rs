# TikTok Network Research

> **V1 — superseded as the network reference** by `TIKTOK_NETWORK_INTERFACES.md` and
> `TIKTOK_WEB_ARCHITECTURE.md` (V2). The transport observations here remain valid input; the
> "no media URL could be obtained" premise is falsified (E19/E20).

**Observed:** 2026-12-14. **Scope:** what a client must handle at the transport layer, and what
was actually measured versus what remains unknown. No authenticated traffic, no media download
(no media URL could be obtained legitimately), no evasion.

Tags: `[F]` fact, `[H]` hypothesis, `[A]` assumption, `[U]` unresolved.

---

## 1. Host inventory

`[F]` Hosts encountered in official docs, in the public web pages, and in API example payloads:

| Host | Role | Auth | Notes |
|---|---|---|---|
| `www.tiktok.com` | web app, OAuth authorize, player, oEmbed | cookies/clearance for app; open for `/player/v1` and `/oembed` | behind WAF for app routes |
| `open.tiktokapis.com` | Display API + OAuth token endpoints | Bearer token / client_secret | the supported API host |
| `developers.tiktok.com` | docs, app portal | none | — |
| `p16-sign.tiktokcdn.com`, `p16-sign-sg.tiktokcdn.com`, `p16-sign.tiktokcdn-us.com` | cover images | signed query (`x-expires`, `x-signature`) | TTL 6 h for Display API covers |
| `*-sign.tiktokcdn*.com` / `tos-*` object hosts | media objects | signed, expiring | observed only as URL *shapes* in docs; never fetched |
| `sf16-*.ttwstatic.com` | static assets for web/dev site | none | cacheable |

`[F]` There is no documented media host, because there is no documented media URL. Any media
hostname a client would use comes from an embed/private surface, which is out of scope.

---

## 2. What was measured, and what was not

### 2.1 Measured

* **Official API responses** — only documentation examples were read; no live API call was made
  (no credentials). `[F]`
* **`www.tiktok.com` app routes** — WAF challenge, 1,462 bytes, deterministic across UAs. `[F]`
* **`/player/v1/{id}`** — 38,790-byte SSR document, no media fields. `[F]`
* **`/oembed`** — 200 JSON, iframe HTML. `[F]`
* **`/api/item/detail/`, `/api/user/detail/` unsigned** — 200 with zero-length body. `[F]`
* **Loopback transport model** — p04 measured how a 6 MiB object behaves under 1 ms / 35 ms /
  120 ms RTT with per-connection bandwidth caps (synthetic; see §4).

### 2.2 Not measured (and why)

* **TLS handshake, HTTP/2, connection reuse against TikTok** — a media URL would be required;
  none is obtainable without breaching access controls. `[U]`
* **CDN throughput, geographic variability, IPv6** — same reason. `[U]`
* **Range-request support on TikTok CDNs** — cannot be verified without a URL. `[H]` (M) most
  large CDNs support `Range`, but this must be re-verified the first time a legitimate media URL
  exists.
* **`open.tiktokapis.com` latency** — requires a token. `[U]`

This asymmetry is itself a finding: **the research project could measure everything except the
part that matters for playback**, because playback is not publicly available.

---

## 3. Transport requirements a client must meet regardless

`[F]`/`[H]` These follow from the documented surfaces, independent of media:

1. **TLS 1.2+, SNI, HTTP/2.** `[H]` (H) `open.tiktokapis.com` is a normal modern API; ALPN `h2`
   is expected. The client must not pin to HTTP/1.1.
2. **Bearer auth with short-lived tokens.** `[F]` 2-hour access tokens mean a refresh path that
   must survive sleep/resume and clock skew. A token can expire while the app is suspended; the
   client must refresh *before* use, not after a 401.
3. **429 with `rate_limit_exceeded`.** `[F]` 600/min per endpoint, sliding window. The client
   needs a token-bucket per endpoint and must surface backoff, not retry storms.
4. **Signed, expiring media/covers.** `[F]` `x-expires`/`x-signature`; 6 h for covers. Cache with
   expiry metadata; on `403`, re-resolve from the API rather than mutating the URL.
5. **Redirects and host changes.** `[H]` (M) TikTok rotates CDN hostnames; a client must follow
   redirects and not hardcode a host per object.
6. **`Retry-After` / exponential backoff with jitter.** `[A]` (H) standard practice; not
   confirmed for TikTok specifically.
7. **Clock sync.** `[F]` cursors are UTC ms and tokens are time-bounded; a device with a skewed
   clock will page incorrectly and fail refreshes.

---

## 4. Transfer strategy: the measured model

p04 (see `prototypes/p04_range_prefetch/README.md`) compared three clients against a 6 MiB
object with per-connection latency and bandwidth caps:

| Profile | A: one sequential GET | B: read 64 KiB only | C: 64 KiB + 4×256 KiB workers |
|---|---|---|---|
| 1 ms, 25 MiB/s | 1.480 s complete | 28.4 ms to 127 KiB | 31.0 ms first / **482 ms** complete |
| 35 ms, 6 MiB/s | 1.533 s complete | 45.1 ms to 64 KiB | 62.4 ms first / **695 ms** complete |
| 120 ms, 1.5 MiB/s | 4.581 s complete | 125.0 ms to 64 KiB | 171.1 ms first / **1.996 s** complete |

**Findings `[F]` (for the model):**

* Parallel ranges are a **throughput** win (2.3× on the 120 ms link) and a **latency loss**
  (a second connection costs one RTT before the first useful byte).
* On a fast link, one sequential request is strictly better.
* Therefore the policy must be adaptive: start one sequential GET; escalate to ranges only when
  measured throughput predicts the buffer will underrun, or on seek.

`[H]` (M) With HTTP/2 the first-block penalty disappears (no new connection), so a
"first block on a second *stream*" design is defensible where a second *connection* is not.

---

## 5. Failure taxonomy for the network layer

`[F]` Where documented; otherwise `[H]`/`[A]`.

| Failure | Signal | Required client behaviour |
|---|---|---|
| WAF challenge | 200 + short HTML shell | do not parse; surface "web access blocked" (never auto-solve) |
| Token expired | 401 / `access_token_invalid` | refresh once, retry once, then re-auth |
| Rate limited | 429 `rate_limit_exceeded` | back off per endpoint; queue UI requests |
| Scope missing | 403 / `scope_not_authorized` | disable the feature, explain which scope |
| Cover expired | 403 from CDN | re-resolve via `/v2/video/query/` |
| Media 403 | 403/410 | re-resolve source; if none, fail the item, not the session |
| Network drop | timeout/reset | resume from byte offset (range) if the source supports it |
| Truncated body | `Content-Length` mismatch | discard partial block, retry that block only |
| Clock skew | token `exp` in the past | warn + resync guidance; never silently loop |

`[A]` (M) The exact error codes for some of these are not published in the pages fetched; the
error-handling reference (`/docs/en/tiktok-api-v2-error-handling`) was not transcribed. Treat the
right-hand column as the required *behaviour*, and the left as "some signal in this family".

---

## 6. Privacy of the network layer

`[F]` A client that only calls `open.tiktokapis.com` and the embed player leaks: the user's IP,
the app's `client_key`, and the ids of the videos it displays. It does not need to send device
fingerprints, and must not.

`[F]` The ToS (§III.3(h)) forbids building profiles/databases about individuals from TikTok data.
Logging must therefore default to **ids and counts, never descriptions or author handles**, and
must be opt-in and local.

`[H]` (H) A "request signing" client necessarily transmits a fingerprint-like surface, which is
both a privacy cost and a detection surface. Another reason to avoid it.

---

## 7. Open questions (tracked, not answered)

1. Does `open.tiktokapis.com` support HTTP/2 and connection reuse well enough that a desktop app
   can keep one connection alive across a session? `[U]`
2. What is the real `429` recovery window, and is there a `Retry-After` header? `[U]`
3. Are Display API cover URLs stable across regions, or do they pin to an edge? `[U]`
4. Does the embed player require a `Referer` matching a registered domain for playback to work
   inside a native webview? `[H]` (M) likely, given the per-domain usage limits. `[U]`
5. Do TikTok CDNs honour `Range` for the media objects behind the embed player? `[U]` — this is
   the single measurement that would most change the media design, and it is blocked until a
   legitimate media URL exists.

---

## 8. Conclusions

1. The network layer for the **supported** surface is ordinary: HTTPS, bearer tokens, 429
   backoff, and expiring signed URLs. Nothing exotic is required.
2. The network layer for the **desired** surface (feed + media) is gated by access controls and
   signatures, and is contractually prohibited. No amount of client engineering changes that.
3. Transfer policy should be adaptive, not fixed: p04 shows the "always prefetch blocks" default
   is wrong for short clips on fast links and right for long clips on slow ones.
4. The largest unknown is CDN behaviour for media, and it cannot be measured without
   authorisation. It is recorded as `[U]`, not guessed.

**Confidence:** High for observed HTTP behaviour; High for p04's *relative* ordering; Low for any
absolute throughput claim about TikTok infrastructure.

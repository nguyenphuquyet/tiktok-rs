# ADR-0003 — HTTP Client and TLS Stack

**Status:** Accepted
**Date:** 2026-12-14
**Related:** `TIKTOK_NETWORK_RESEARCH.md` §3, `SECURITY_REVIEW.md` S3/S6

---

## Context

The client calls exactly one API host (`open.tiktokapis.com`), one OAuth host
(`www.tiktok.com`), and an image CDN. It needs HTTP/2, connection reuse, timeouts, redirect
limits, per-endpoint rate limiting, and a TLS stack that does not drag OpenSSL onto Windows.

It must also be boring: this is not the place to innovate.

## Decision

**`reqwest` 0.12 with `rustls`** (via `rustls-tls` feature), `gzip`, `json`, `http2`, and
`charset` off (TikTok is UTF-8). One `Client` per process, configured once:

```rust
Client::builder()
    .user_agent(format!("TikTokRS/{} (+https://example.invalid)", env!("CARGO_PKG_VERSION")))
    .https_only(true)
    .http2_adaptive_window(true)
    .connect_timeout(Duration::from_secs(10))
    .timeout(Duration::from_secs(30))
    .redirect(Policy::limited(5))
    .pool_idle_timeout(Duration::from_secs(90))
    .build()?
```

Rate limiting lives **outside** the client (`api::limits`), as a token bucket per endpoint, so it
can be tested and tuned without touching transport code.

## Alternatives considered

| Option | Why rejected |
|---|---|
| `hyper` + `tower` directly | Rebuilds pooling, redirects, decompression; more control than needed |
| `ureq` | Blocking; would force a thread per request |
| `isahc` (libcurl) | Extra native dependency; curl's TLS config is a second surface |
| `surf` | Smaller ecosystem, async-std lineage |
| `native-tls` (Schannel/Secure Transport) | Platform variance, harder to reason about; keep as an optional feature for corporate TLS-inspection environments `[A]` |

## Consequences

**Positive**

* No OpenSSL on Windows; reproducible TLS behaviour across platforms.
* HTTP/2 and pooling give connection reuse, which p04 shows matters more than range
  parallelism for start-up (`prototypes/p04_range_prefetch`).
* `https_only(true)` and a 5-hop redirect limit are one line each.

**Negative / risks**

* `rustls` does not consult the OS trust store by default; enterprise MITM proxies will fail. Ship
  `rustls-native-certs` or an opt-in `native-tls` feature, and document it.
* `reqwest`'s `trace` logging prints headers; pin its filter to `info` in release
  (`SECURITY_REVIEW.md` S3).
* A single long-lived client means a bad DNS result is cached; `pool_idle_timeout` and a retry on
  connect mitigate.

## Rules

1. **No UA spoofing.** The UA identifies the app; the WAF was not fooled by a browser UA anyway
   (`TIKTOK_WEB_ARCHITECTURE.md` §2), and spoofing is a circumvention posture this project rejects.
2. **No certificate-validation bypass**, ever, not even behind a feature flag.
3. **Body size limits** at the reader (8 MiB JSON, 32 MiB image) to avoid memory exhaustion.
4. **All requests carry `Accept: application/json`** except image fetches.
5. **Timeouts are mandatory**; a request without one is a review failure.
6. **429 and `Retry-After`** are handled by the rate limiter, not by ad-hoc retries in call sites.

## Evidence

* `[F]` TikTok documents `open.tiktokapis.com` over HTTPS with bearer tokens and a 600/min
  per-endpoint limit (`TIKTOK_OFFICIAL_API.md` §3.5).
* `[F]` ytm-rs uses `reqwest` 0.12 with `default-tls`, gzip, json, socks (`Cargo.toml:26`), which
  validates the crate choice but not the TLS backend.
* `[A]` (H) `http2_adaptive_window` is a reasonable default; not measured against TikTok.

## Revisit triggers

* TikTok requiring a specific TLS fingerprint (it does not, for the official API).
* Corporate deployment requiring OS trust only.

# ADR-0010 — API Integration Strategy

**Status:** **Superseded for the data plane by `ADR-0012-html-first-data-plane.md`** (V2,
2026-12-14). The official-API work remains valid as an optional secondary source. Original status:
Accepted.
**Date:** 2026-12-14
**Related:** `TIKTOK_OFFICIAL_API.md`, `API_CAPABILITY_MATRIX.md`, `TIKTOK_WEB_ARCHITECTURE.md`,
`TIKTOK_NETWORK_RESEARCH.md`, `LEGAL_AND_COMPLIANCE.md` §9, `ADR-0003-http-client.md`,
`ADR-0004-auth-strategy.md`

---

## Context

There are two ways to get TikTok data into a native client, and they lead to different products:

1. **The official API** — three Display endpoints, an OAuth Login Kit, an embed player. Documented,
   rate-limited, reviewed, and narrow. It describes videos but does not deliver them.
2. **The web client's private API** — the same calls `www.tiktok.com` makes. Rich (feeds, search,
   comments), but behind a WAF challenge and runtime request signing, and prohibited by the
   Developer Terms (§III.3(a) reverse engineering, (m) bypassing access measures, (p) replicating
   the service, (r) anything not expressly authorised).

Observation on 2026-12-14 confirmed the second path is not a matter of effort: `www.tiktok.com/`
returned a 1,462-byte WAF shell with and without a browser UA, and unsigned calls to
`/api/item/detail/` and `/api/user/detail/` returned `200` with an **empty body**. The web player's
SSR page contained no `playAddr`, no `bitrateInfo`, and no `<video>` — media URLs are minted at
runtime behind signed requests that this research did not attempt to reproduce.

The project brief forbids inventing endpoints, tokens, or headers; forbids bypassing auth, CAPTCHA,
rate limits, or anti-bot measures; and forbids a webview playback workaround. The legal review
independently forbids the same things. So the strategy question is not "which path is richer" but
"how do we build the best product on the only permitted path, and how do we make the boundary
impossible to cross by accident?"

## Decision

**Official API only, capability-gated in types, with no web-surface integration except a
user-initiated hand-off to the system browser.**

### 1. Endpoint allow-list

The client may call exactly:

| Surface | Endpoint | Notes |
|---|---|---|
| OAuth | `https://open.tiktokapis.com/v2/oauth/token/` (via broker) | `ADR-0004`; device never holds the secret |
| OAuth | revoke endpoint | on sign-out |
| User | `GET /v2/user/info/` | `fields=` sparse selection |
| Videos | `POST /v2/video/list/` | `max_count` ≤ 20, cursor in ms |
| Videos | `POST /v2/video/query/` | ≤ 20 ids client-side cap |
| Link preview | `https://www.tiktok.com/oembed?url=…` | unauthenticated, metadata only |
| Media (no) | — | there is no supported media endpoint |

Anything else is a bug. CI greps the workspace for `tiktok.com/api/`, `X-Bogus`, `msToken`,
`verifyFp`, `webapp.*sign`, and `signature` in network code, and fails on a match.

### 2. Capability gating in types

`ContentSource` (`INTERFACE_CONTRACTS.md` §1) exposes **only** `own_profile`, `list_own_videos`,
`query_videos`, and `resolve_link`. There is no method for a feed, another user's videos, search,
comments, or media. `core` defines:

```rust
pub enum PolicyError {
    UnsupportedSurface { surface: &'static str },
}
```

`PolicyError::UnsupportedSurface` is returned (release) or asserted (debug) when code asks for a
surface the product does not support. A UI affordance for such a surface must not exist; if one is
added by mistake, it fails loudly in development and degrades cleanly in production. This is the
capability matrix made structural (`PROPOSED_ARCHITECTURE.md` §7).

### 3. Request discipline

* **One `reqwest::Client`**, HTTP/2, connection pooling, `rustls`, gzip. No native TLS in the
  default feature set (`ADR-0003`).
* **Per-endpoint token bucket** at 600 requests/minute, with a burst below the documented ceiling;
  `429` honoured with `Retry-After` when present, exponential backoff with jitter otherwise, and a
  user-visible "rate limited until" state (`INTERFACE_CONTRACTS.md` §6).
* **`Authorization: Bearer <access_token>`** injected in one place. No cookies. No browser
  headers. A single `User-Agent` that identifies the app and version; **no UA spoofing** (it did
  not pass the WAF anyway).
* **Sparse fields.** Request only what is displayed; this is both bandwidth and a smaller parsing
  surface.
* **Cursors are opaque.** Store the server's value verbatim, in **milliseconds**; never derive it
  from `create_time` (seconds) (`TIKTOK_DATA_MODELS.md` §1.3).
* **Envelope, not status code.** `error.code == "ok"` is the success test; the examples show `200`
  with an error code. Carry `log_id` into every error.
* **Size caps and timeouts** on every request; no unbounded body reads (`SECURITY_REVIEW.md` S6).

### 4. No web-surface integration

* **No browser engine** in the product. No WebView2, no CEF, no iframe host.
* **No scraping** of `www.tiktok.com`, the player bundle, or SSR data.
* **No request signing, no WAF solving, no cookie replay.**
* **Embed is a hand-off, not an embed.** `embed_link`/`share_url` may be opened in the **system
  browser** from an explicit user gesture ("Watch on TikTok"). The app does not host TikTok's
  player, does not receive `postMessage` events, and does not claim embed playback as a feature.
  This is stricter than the API permits and follows the project brief (`TIKTOK_OFFICIAL_API.md` §4;
  `LEGAL_AND_COMPLIANCE.md` §3).

### 5. Failure handling

Map every documented signal to a behaviour, not a generic error
(`TIKTOK_NETWORK_RESEARCH.md` §5):

| Signal | Behaviour |
|---|---|
| `401` / token invalid | refresh once (single-flight), retry once, then re-auth |
| `429` | back off per endpoint; queue, do not drop, UI requests |
| `403` scope | disable the feature, name the scope, never retry blindly |
| `403`/`410` cover | re-resolve via `/v2/video/query/`, then fail the item |
| WAF/HTML response | **do not parse**; surface "web access blocked" and stop |
| Timeout/reset | retry idempotent GETs; for POST list, retry only with the same cursor |
| Clock skew | warn, do not loop |

### 6. Testing

* **Fixtures** for every response shape, including error envelopes and the 2026 `is_aigc` addition;
  `insta` snapshots detect schema drift.
* **`wiremock`** for broker and token-refresh flows (rotation, 401, 429).
* **One `live-api` integration test per endpoint**, gated behind a Cargo feature and a token from
  the environment; never in default CI. A developer without credentials still runs the whole suite.
* **A contract test asserts the allow-list**: the `api` crate's route table is the only place a
  URL is constructed, and a unit test asserts its exact contents.

## Alternatives considered

| Option | Verdict |
|---|---|
| **Official-only + capability gating (chosen)** | Compliant, testable, honest. Narrow product. |
| Private web API + signing | Rejected: ToS III.3(a)/(m)/(p), WAF, unbounded maintenance, and the brief forbids it. |
| WebView cookie harvesting (ytm-rs pattern) | Rejected: same clauses, plus credential-handling risk. |
| Embed-player integration in-app | Rejected by the brief as a playback workaround; also opaque to overlays and offline. |
| No API at all (oEmbed only) | Viable fallback product; loses the profile/catalogue features that are legitimately available. |

## Consequences

**Positive**

* The client cannot accidentally depend on an undocumented surface; the type system and CI both
  say no.
* Rate limiting and error mapping are one implementation, not per-call-site folklore.
* Removing features is cheap: delete a method, and the UI cannot compile a call to it.
* The research finding is enforced rather than documented, which is the difference between an
  architecture and a wish.

**Negative / risks**

* **The product is narrow**: own profile, own videos, covers, link preview, and a browser hand-off.
  That is the honest ceiling of the official surface (`API_CAPABILITY_MATRIX.md` §7).
* **The broker is a hard dependency** for account features (`ADR-0004`); without it, only
  unauthenticated oEmbed works.
* **App review is a product gate**: "Apps must not be for private or personal use" excludes hobby
  distribution unrelated to a public product.
* **The allow-list will be tested by pressure**: a stakeholder asking for "just the feed" meets a
  `PolicyError`, not a sprint.
* **API drift** (new fields, changed limits, deprecations) is a standing maintenance cost;
  snapshots and envelope tolerance reduce it but do not remove it.

## Invariants

1. **No URL is constructed outside `api`'s route module.** A test asserts the route table equals
   the allow-list above.
2. **No undocumented endpoint, signature, token, or header exists in the codebase**, verified by CI
   grep and review.
3. **No browser engine is linked** into any product crate (`cargo tree` check for `wry`,
   `webview2`, `webkit2gtk`, `cef`).
4. **The device never holds `client_secret`**; only the broker does (`ADR-0004`).
5. **Every request passes the token bucket**; there is no "internal" bypass for convenience.
6. **`error.code` decides success**, not HTTP status.
7. **`log_id` is preserved** in every surfaced error; it is the only support handle.
8. **A capability that is BLOCKED has no trait method and no UI entry point.**
9. **The `User-Agent` identifies the app and version** and is never a browser string.
10. **The embed hand-off is gesture-only** and uses the system browser.

## Evidence

* `[F]` Display API endpoints, scopes, pagination, Video Object fields, 6 h cover TTL, 600/min rate
  limits — `TIKTOK_OFFICIAL_API.md` §3, docs updated 2026-11-26/30.
* `[F]` Embed player is documented and controllable, but requires a web engine and is excluded by
  the brief — `TIKTOK_OFFICIAL_API.md` §4, 2026-12-07.
* `[F]` WAF shell on `www.tiktok.com`; empty bodies from unsigned API calls; no media URLs in SSR
  HTML — `TIKTOK_WEB_ARCHITECTURE.md` §2–§4, observed 2026-12-14.
* `[F]` Developer Terms III.3(a), (g), (m), (p), (r); app review "not for private or personal use"
  — `LEGAL_AND_COMPLIANCE.md` §2.
* `[F]` p04: fetch strategy must be adaptive; excessive prefetch is both a latency and a ToS
  (III.3(g)) risk.
* `[A]` (M) 600/min is sufficient for a single-user client; the binding constraint is scope, not
  quota.

## Revisit triggers

* TikTok publishes a native playback or feed programme → add a `ContentSource` implementation and
  a `PlaybackSource` producer; this ADR's allow-list grows, the rest of the architecture does not.
* A public-client token exchange (no secret) ships → the broker becomes optional (`ADR-0004`).
* The Data Portability API becomes relevant (user export) → it is a separate surface with its own
  scopes and must be added deliberately, not by widening the allow-list.
* A documented endpoint is deprecated → remove it, add the replacement, update the matrix and this
  ADR in the same change.

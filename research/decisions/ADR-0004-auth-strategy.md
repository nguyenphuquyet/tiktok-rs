# ADR-0004 — Authentication Strategy

**Status:** **Deferred / superseded as the v1 default by `ADR-0014-anonymous-first-session.md`**
(V2, 2026-12-14). The OAuth analysis remains the path if an authenticated mode is ever approved.
**Amended 2026-12-14:** the *web-session* alternative is now researched separately in `ADR-0015`
(opt-in, non-default, identity-only handoff). OAuth remains deferred and is **not** the mechanism
chosen for the web-equivalent mode.
Original status: Accepted.
**Date:** 2026-12-14
**Related:** `AUTHENTICATION_ARCHITECTURE.md`, `prototypes/p01_oauth_loopback`, `SECURITY_REVIEW.md` S1/S2/S5

---

## Context

TikTok's Desktop Login Kit documents a native-friendly authorization flow: browser consent,
loopback redirect (`http://127.0.0.1:*/callback/`), PKCE with a **hex** SHA-256 challenge
(2026-11-26). The token endpoint (`POST https://open.tiktokapis.com/v2/oauth/token/`,
2026-11-30) requires `client_secret`, and the token-management guide says to call it from a server,
"not from client-side code", because the secret "must never be exposed to users".

So the redirect half is natively solvable and the token half is not. That asymmetry is the whole
decision.

## Decision

**Desktop OAuth 2.0 + PKCE, with a vendor-operated token broker.**

1. The desktop app owns the loopback listener and PKCE verifier (p01 proves it).
2. The app sends `{code, verifier, redirect_uri}` to the broker over TLS.
3. The broker performs the exchange/refresh with `client_secret` and returns a `TokenSet`.
4. Tokens are stored in the OS keyring on the device; the broker is stateless (or stores only
   device-wrapped refresh tokens it cannot read).
5. Refresh is single-flight, replaces the whole token set atomically, and runs 5 minutes before
   expiry.

**Explicitly rejected:**

* **Embedding `client_secret` in the binary.** Extractable, shared by all installs, contrary to
  the documented security model.
* **Webview cookie harvesting as a default or as whole-jar capture** (the ytm-rs pattern). Blocked
  by the WAF, requires request signing, and breaches ToS III.3(a)/(m)/(p). **Amended 2026-12-14:**
  an **opt-in, non-default, identity-only** variant is now researched in `ADR-0015` under legal and
  security gates. It does not change this ADR's rejection of a default or whole-jar flow.
* **Asking for a TikTok password in-app.** Phishing pattern; the system browser must own consent.

## Alternatives considered

| Option | Verdict |
|---|---|
| Embedded secret | Rejected — `SECURITY_REVIEW.md` S1 (Critical) |
| Broker (chosen) | Requires a server, but is the only compliant distributed option |
| Cookie harvest | Rejected — ToS + WAF + signatures |
| Manual token paste | Kept only as `dev-tokens` for research/testing |
| No account features | Viable fallback for a "link preview + embed" product |

## Consequences

**Positive**

* The client never holds the app secret.
* The PKCE verifier never leaves the device, so a loopback interception is useless.
* Refresh rotation is handled in one place with one invariant.

**Negative / risks**

* **A server dependency**: uptime, cost, privacy policy, breach exposure. This is a product
  commitment, not a workaround.
* Broker sees refresh tokens unless they are device-wrapped; blind storage is required by design,
  not optional.
* Offline installs cannot sign in; the app must remain usable with cached data.
* Users may not trust a third-party broker with long-lived tokens; the consent screen must say so.

## Invariants

1. `TokenStore::store` replaces the whole set (`INTERFACE_CONTRACTS.md` §2.1).
2. Exactly one refresh in flight; a second caller awaits the first.
3. The new refresh token is persisted before the new access token is used.
4. A failed refresh clears the session and prompts re-auth; it never loops.
5. `state` is compared before `code` is read; the listener is single-use.
6. Tokens are `SecretString`; no `Debug`/`Display`/log path exposes them.

## Evidence

* `[F]` Redirect rules and hex PKCE: `login-kit-desktop`, 2026-11-26.
* `[F]` `client_secret` required; "store them on your server": `oauth-get-a-user-access-token`,
  `login-kit-manage-user-access-tokens`, 2026-11-30.
* `[F]` 2 h / 180 d; rotation invalidates the previous refresh token: same page.
* `[F]` p01: loopback handshake 0.66 ms RTT / 0.75 ms end-to-end, 20/20 ephemeral ports, state
  mismatch → 400, denial handled, noise tolerated.
* `[F]` WAF challenge on `www.tiktok.com`, 2026-12-14 (`TIKTOK_WEB_ARCHITECTURE.md` §2).

## Consequences for scope

If the project will not operate a broker, then it does **not** get account features. The honest
alternatives are: a developer build with `dev-tokens`, or a product that uses only unauthenticated
surfaces (oEmbed + embed player). This ADR does not pretend otherwise.

## Revisit triggers

* TikTok introduces a public-client token exchange (no secret) for desktop — then the broker
  becomes optional and this ADR is superseded.
* TikTok approves a device-code flow.
* The product drops account features.

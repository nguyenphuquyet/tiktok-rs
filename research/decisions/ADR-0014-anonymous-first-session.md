# ADR-0014 — Anonymous-First Session Policy

**Status:** Proposed (for human approval). **Amended 2026-12-14 by `ADR-0015`/`ADR-0016`:**
anonymous remains the default and only shipping mode; the "no cookie capture" rule is narrowed to
"no capture in the default build", and an **opt-in, non-default, research-only** web-session mode is
defined there, subject to legal sign-off.
**Date:** 2026-12-14
**Deciders:** architecture research
**Related:** `AUTHENTICATION_AND_SESSION.md`, `SECURITY_RESEARCH.md`, `ADR-0004` (V1 auth strategy),
`ADR-0015` (isolated WebView handoff), `ADR-0016` (multi-account), `LEGAL_AND_COMPLIANCE.md`
§2.4/§9/§18–§21

---

## Context

TikTok's web identity has three layers (`AUTHENTICATION_AND_SESSION.md` §2):

1. an **anonymous device identity** — `ttwid` (127 chars, 1 year, HttpOnly/Secure/SameSite=None),
   plus `tt_csrf_token` and `tt_chain_token` (E14);
2. a **web session** — cookies issued after a user signs in on tiktok.com, gated by WAF/CAPTCHA
   and request signing;
3. **authorization** — what that account may do (writes, Following, notifications, DMs).

The open reads verified in V2 work with **no cookies at all** (comments, E15) or with the
anonymous identity only (SSR pages). The gated reads and all writes need layer 2, which the
project will not obtain by harvesting cookies, replaying clearance, or signing requests
(`ADR-0011`).

V1's `ADR-0004` assumed OAuth PKCE + a token broker for the official API. That remains a valid
path *if* the official API ever provides web-equivalent reads, but it is not the v1 plan.

---

## Decision

**Default and only shipping mode: anonymous. The client holds no TikTok credential, no web
session cookie, and no refresh token. Any future authenticated mode must be user-driven through a
real browser surface and must never collect a password.**

Rules:

1. **Anonymous identity is allowed.** Persist `ttwid` only as an opaque device id, with a
   "reset anonymous identity" control. It is not a login and must not be presented as one.
2. **No credential UI.** The app never renders a TikTok password field, never asks for a code,
   and never accepts a pasted cookie/session token.
3. **No cookie harvest in the default build.** v1 has no embedded WebView, no child-process browser,
   and no flow that reads another app's cookie jar. The opt-in mode in `ADR-0015` is a separate,
   feature-gated, legally gated research path; it is never a default and never present in a
   shipping anonymous build.
4. **No session transfer.** No import/export of cookies, `ttwid` bundles, or storage state.
5. **Gated surfaces are disabled with an explanation**, not silently retried.
6. **A future authenticated mode, if approved, must be one of:**
   * **OAuth loopback** (if TikTok offers a desktop-capable OAuth flow with equivalent scopes),
     with PKCE, a single-use loopback listener, `state` check, and tokens in the OS keyring; or
   * **user-driven browser sign-in** where the token is delivered to the app by the vendor's
     documented redirect — never by reading the browser's cookie store.
   A webview cookie-capture design is **not approved as a default by this package**. `ADR-0015`
   defines an opt-in, non-default research path for it; implementation still requires that ADR's
   gates, a dedicated security review, explicit user consent, a separate disposable profile,
   identity-only capture, keyring-only storage, and legal sign-off. It must never be the default.
7. **Writes are out of scope until an authenticated mode exists**, because every write needs
   session + CSRF + attestation (B2+B4).

---

## Why anonymous-first is the right default

* It is sufficient for the verified product: feed sample, profile metadata, comments, replies,
  suggestions, oEmbed, media.
* It has no secret to leak, no account to take over, and no keyring dependency.
* It keeps the product honest: the client cannot pretend to be signed in.
* It avoids the single most legally and ethically fraught pattern in this space (cookie
  harvesting).

---

## Consequences

**Positive**

* Zero credential risk in v1; the threat model shrinks to local data and network input.
* No OAuth broker, no client secret, no token refresh race.
* The app can ship without TikTok app review (though legal review is still required).

**Negative / risks**

| Risk | Severity | Mitigation |
|---|---|---|
| Following, likes, follows, comments-posting, notifications, DMs unavailable | High (product) | explicit capability states; no fake UI |
| Personalised feed unavailable | High | sample feed + honest "requires web client" state |
| Users expect a login button | Medium | explainer in settings; "Open tiktok.com in browser" |
| Future auth pressure leads to a shortcut | High | this ADR + CI greps + security review |

**Neutral**

* Anonymous `ttwid` may occasionally be reissued; the client treats it as ephemeral and never
  depends on its stability.

---

## Alternatives considered

| Alternative | Verdict |
|---|---|
| **WebView cookie capture** (ytm-rs pattern) | **Rejected as a default and as whole-jar capture.** Re-scoped by `ADR-0015` as an opt-in, feature-gated, identity-only, legal-gated research mode. Whole-jar capture would import attestation state and remains rejected. |
| **Manual cookie paste** | **Rejected**: credential handling, easy to phish, leaks in logs |
| **OAuth PKCE now** | Not possible for web-equivalent reads; official scopes do not cover feed/comments/media |
| **No persistence at all** | Acceptable fallback; `ttwid` persistence is an optimisation, not a requirement |
| **Device-code flow** | No evidence TikTok offers one for this surface |

---

## Security requirements if authenticated mode is ever added

1. Tokens in the OS keyring only; refuse plaintext fallback.
2. `SecretString`/redacted `Debug`; CI grep for `expose_secret`.
3. Single-flight refresh with a generation counter.
4. Loopback listener: `127.0.0.1`, random port, single use, `state` check in constant time, 120 s
   timeout.
5. No token in URLs, logs, crash reports, or support bundles.
6. A visible "sign out and delete session" that removes keyring entries and cached identity.
7. A written privacy policy covering the account identity and any broker.

---

## Evidence

* `[F]` `ttwid` 127 chars, 1 year, HttpOnly/Secure/SameSite=None; `tt_csrf_token`,
  `tt_chain_token` (E14).
* `[F]` Comments work cookie-less (E15); replies and suggestions likewise (E16/E17).
* `[F]` `following/item_list` and `inbox/notice_count` return `400`; gated reads return 0 B
  (E18).
* `[F]` CSP lists Arkose/hCaptcha/reCAPTCHA/captchami (WAF/sign-in surfaces).
* `[F]` Developer Terms III.3(a)/(m) (`LEGAL_AND_COMPLIANCE.md` §2.1–2.2).

---

## Amendment — 2026-12-14 (Section 7)

Section 7 asks for the login/session experience to be researched. This ADR's **default** is
unchanged: anonymous, no credential, no browser engine. What changes is the absolute wording:

* The blanket "no cookie capture" is narrowed to "no cookie capture in the default build".
* `ADR-0015` defines the opt-in mode: isolated WebView child process, disposable per-account
  profile, **identity-only** capture, explicit attestation deny-list, keyring-only storage, no
  engine after handoff, no page automation.
* `ADR-0016` defines multi-account isolation.
* `ADR-0011` remains intact: no signing, no clearance replay, no WAF/CAPTCHA solving. Capturing an
  identity cookie is not capturing attestation, and the deny-list is what keeps that distinction
  true in code.

**This amendment is not a reversal.** A shipping release that enables the mode still requires the
gates in `ADR-0015` (human acceptance, legal sign-off, authorized accounts, prototypes, security
review). If those are not met, the product ships exactly as this ADR originally specified.

---

## Revisit triggers

* TikTok publishes a desktop OAuth flow with web-equivalent scopes.
* A partner agreement grants authenticated reads/writes.
* The anonymous identity stops being sufficient for the open reads (then the product scope must be
  re-decided, not the policy relaxed).

# Authentication Architecture (V2.1)

**Status:** research and design only. **No authentication code exists.** The authenticated mode
described here is **opt-in, non-default, and not approved for shipping**; it becomes implementable
only after `ADR-0015` and `ADR-0016` are accepted, legal sign-off is obtained, and authorized test
accounts are available.

**Date:** 2026-12-14. **Supersedes:** the V1 OAuth-only version of this file. The V1 analysis is
retained as Appendix A because its mechanics remain correct for the official Developer API.

**Scope:** how a native Rust desktop client can reproduce TikTok Web's **login and session**
experience as closely as is technically and legitimately possible, while keeping the default
client anonymous (`ADR-0014`).

---

## 1. The constraint that shapes everything

The mission's Section 7 fixes four rules. They are not preferences, and the design is derived from
them rather than merely compatible with them:

1. **Every credential interaction happens in a browser surface owned by TikTok.** Password, phone,
   e-mail, one-time code, QR scan, passkey assertion, CAPTCHA, and any 2FA challenge are entered
   **into TikTok's own page** inside an isolated WebView. The native UI never renders a credential
   field and never receives the typed values. `[A]`
2. **The WebView is on demand and temporary.** It is spawned for sign-in, used, and destroyed.
   Playback, feeds, comments, and navigation stay native. No browser engine remains alive after
   handoff. `[A]`
3. **Only session identity is captured.** The client reads the resulting cookie state, filters it
   through a documented policy, and stores only what identifies the session. Attestation and WAF
   artefacts are **never** captured or replayed (`ADR-0011`, `ADR-0015` §4). `[A]`
4. **Nothing is bypassed.** No CAPTCHA solving, no WAF emulation, no clearance-cookie forgery, no
   request signing, no credential collection, no rate-limit evasion. A challenge that the client
   cannot legitimately pass is a terminal state, not a retry problem. `[A]`

These rules produce a design that is **mechanically conventional** and **contractually fraught**.
The engineering is mostly known-good; the legal position is not (§6, `LEGAL_AND_COMPLIANCE.md`
§18–§21).

---

## 2. Two families of authentication, and why both are needed

TikTok exposes two unrelated identity systems. They answer different questions and cannot be
substituted for one another.

| | **A. Official OAuth (Developer API)** | **B. TikTok Web session** |
|---|---|---|
| What it authenticates | an app to `open.tiktokapis.com` | a browser session on `www.tiktok.com` |
| Identity artefact | `access_token`, `refresh_token`, `open_id` | `sessionid`/`sid_tt`-class cookies |
| User consent surface | system browser, TikTok authorize page | TikTok login page |
| What it unlocks | documented Display/Content Posting scopes | whatever the web session can do, **minus** attestation-gated routes |
| Secret handling | needs `client_secret` at exchange | no app secret; the user's session is the secret |
| Distribution legality | governed by Developer Terms; app review | governed by consumer Terms; **adverse** (§6) |
| Fit to the product | cannot read feeds, comments, or media | closest to TikTok Web, but does not remove the attestation gate |
| Verdict | **FEASIBLE WITH LIMITATIONS** (needs a broker) | **FEASIBLE WITH LIMITATIONS** (mechanism verified; end-to-end unverified) |

`[F]` The two systems are documented as separate products: Login Kit issues tokens for the
Developer API; the web login issues browser cookies. Neither converts into the other.

**The decisive asymmetry:** OAuth gives **permission without a web session**; web login gives a
**web session without permission to be a client**. Neither gives both. The product objective is
TikTok-Web-equivalent, so family B is the only path to the *experience*; family A is the only path
with a *vendor relationship*. The design keeps both, uses B for the opt-in web mode, and leaves A
as a deferred alternative (`ADR-0004`).

---

## 3. Family A — official OAuth, compressed

The full mechanics remain in Appendix A and `ADR-0004`. The load-bearing facts:

`[F]` The Desktop Login Kit supports browser consent with a **loopback redirect**
(`http://127.0.0.1:*/callback/`) and **PKCE** (hex SHA-256 challenge). `[F]` The token endpoint
requires `client_secret`, and the documentation says to call it from a server, "not from
client-side code", because the secret "must never be exposed to users".

Consequences:

* The **redirect half is natively solvable** and was measured in p01 (0.75 ms accept→validate→reply;
  20/20 ephemeral binds). `[F]`
* The **token half is not**: a distributed binary cannot hold a shared secret. A vendor-operated
  token broker is required, which turns the product into a service with uptime, privacy, and cost
  obligations. `[A]`
* Even with a broker, the scopes do not cover the web feed, comments, or media. OAuth therefore
  **cannot** satisfy the product objective; it is an additive, vendor-sanctioned workstream.
  `[F]` (scope documentation) / `[A]`

**Verdict:** keep as a deferred option. Do not build a broker for a mode that cannot reach the
product's core surfaces.

---

## 4. Family B — isolated WebView session handoff

### 4.1 The shape in one diagram

```
┌──────────────────────────────┐         ┌──────────────────────────────────────┐
│ tiktok-rs (native, egui)     │         │ child process: tiktok-rs auth-login  │
│                              │  spawn  │                                      │
│ 1. user clicks "Sign in" ────┼────────►│ 2. tao window + wry WebView          │
│    consent + explanation     │         │    fresh profile dir, per account    │
│                              │         │                                      │
│                              │         │ 3. loads TikTok's own login page     │
│                              │         │    user types / scans / verifies     │
│                              │         │    natively: nothing                  │
│                              │         │                                      │
│                              │         │ 4. detects landing + session cookie  │
│                              │         │ 5. applies CookiePolicy              │
│                              │         │ 6. writes sealed snapshot to keyring │
│ 8. closes, deletes profile ◄─┼─────────│ 7. exits (engine gone)               │
│ 9. loads snapshot, native    │  status │                                      │
│    requests, WAF-classified  │         │                                      │
└──────────────────────────────┘         └──────────────────────────────────────┘
```

The WebView is a **separate process** and a **separate profile**. It is not embedded in the app's
window, not persistent, and not reused across accounts. `[A]` (child-process precedent: ytm-rs
`src/login.rs`, E23).

### 4.2 Why a child process rather than an in-app window

| Reason | Evidence / status |
|---|---|
| Two GUI event loops in one process crashed the reference implementation (`STATUS_FATAL_USER_CALLBACK_EXCEPTION`) | `[F]` ytm-rs source comment, E23 |
| All browser memory returns to the OS when the child exits | `[A]`, same design |
| A WebView crash cannot take down playback or the feed | `[A]` |
| The browser dependency can be compile-time gated out of headless/CI builds | `[A]` |
| A per-account profile directory is trivially isolated per child | `[A]` |

The cost is a second process and a small IPC protocol (§4.5). That cost is lower than the risk of
pumping two event loops in one process.

### 4.3 Platform mechanism (verified APIs)

| Platform | WebView | Cookie enumeration | Profile isolation |
|---|---|---|---|
| Windows | WebView2 (Evergreen) | `ICoreWebView2CookieManager.GetCookies`; `ICoreWebView2Cookie` exposes `IsHttpOnly`, `IsSecure`, `SameSite`, `Expires` (E31) | WebView2 **user data folder** per account (E31) |
| macOS | WKWebView | `WKHTTPCookieStore.getAllCookies`; includes HttpOnly cookies (E32) | `WKWebsiteDataStore` with a data-store identifier (macOS 14+); older versions share the default store (E34 notes) |
| Linux | WebKitGTK | `webkit_cookie_manager_get_all_cookies` (E33) | `WebKitWebsiteDataManager` base data directory, or ephemeral (E33) |
| Abstraction | `wry` | `cookies()` / `cookies_for_url()`; `WebContext::new(Some(dir))`; `PageLoadEvent::Finished` (E34) | per-context directory; macOS needs the native data-store identifier |

`[F]` HttpOnly cookies are visible to the **host application** through these APIs even though page
JavaScript cannot read them. That is the mechanism the handoff depends on. It is also why the
handoff cannot be replaced by `document.cookie`.

`[H]` `wry`'s `cookies_for_url` is exact-host on macOS in the reference implementation's experience,
so the client enumerates all cookies and filters by domain suffix instead (E23, E34).

### 4.4 What is captured — and what is deliberately not

This is the point where Section 7 and `ADR-0011` meet. The naive implementation captures the whole
`.tiktok.com` jar. That would import `msToken`, `_abck`, `bm_sz`, `s_v_web_id`, and similar
anti-bot/WAF state into a non-browser client — i.e. it would **replay the attestation layer** the
project refuses to touch.

The design therefore uses a **positive allow-list** of session-identity cookies and a **deny-list**
of attestation artefacts. The full policy is in `SESSION_MANAGEMENT_DESIGN.md` §3; the short form:

* **capture:** `sessionid`, `sessionid_ss`, `sid_tt`, `sid_guard`, `uid_tt`, `uid_tt_ss`,
  `tt_csrf_token`, `passport_csrf_token`, `ttwid`, `tt_chain_token`, plus routing cookies
  (`store-idc`, `tt-target-idc`), each subject to role confirmation;
* **never capture:** `msToken`, `_abck`, `bm_sz`, `bm_sv`, `ak_bmsc`, `s_v_web_id`, any
  `X-Bogus`/`X-Gnarly` value, and any cookie whose purpose is anti-bot attestation;
* **defer:** OAuth/profile tokens such as `sid_ucp_v1`/`ssid_ucp_v1` are excluded until a test
  proves they are required.

`[H]` The exact cookie set is not observable without an account. The allow-list is a **testable
hypothesis**, not a fact, and the test plan (`AUTHENTICATION_TEST_PLAN.md`) requires adding cookies
one at a time with a recorded role.

**Honest consequence:** excluding attestation cookies probably means some authenticated requests
are still challenged. That is accepted. The client stops at the challenge and offers the isolated
window; it does not import clearance.

### 4.5 Handoff protocol

Default: **keyring-direct**. The child applies the cookie policy and writes the sealed snapshot to
the OS keyring under `service = "tiktok-rs"`, `user = "session/<account_id>"`. It returns only a
status line and the account id on a length-prefixed pipe. Cookie values never cross the process
boundary and never appear on stdout. `[A]`

Fallback: **ephemeral pipe**, only when the keyring is unavailable and the user explicitly chose
session-only mode. The snapshot crosses an anonymous pipe as one length-prefixed frame, the parent
consumes it immediately, and the buffer is zeroized on drop. `[A]`

The child never logs cookie names with values, never writes the snapshot to a file, and exits with a
typed status:

```text
Captured { account_id, cookie_count, captured_at }
Cancelled
TimedOut
ChallengeUnresolved
WebViewUnavailable { reason }
KeyringUnavailable
Failed { class }        // no secret, no message from the page
```

### 4.6 Landing and success detection

Success must not be inferred from a URL alone: TikTok can serve a `200` challenge page (E01), and a
signed-out user can also land on `/foryou`. The design combines three signals:

1. **Page-load event** on an `https://www.tiktok.com/*` URL that is not a login/passport route.
   `[A]`
2. **Presence of at least one strong session cookie** from the allow-list (`sessionid`, `sid_tt`,
   or `uid_tt`). `[H]` names; see §4.4.
3. **Native post-handoff probe**: `GET /foryou` with the captured jar, classified by the WAF
   classifier. An HTML response whose app-context carries a non-anonymous user identity is
   `ProbableAuthenticated`; a challenge is `ChallengeRequired`; an anonymous context is
   `AnonymousOnly`. `[H]` — the signed-in island shape is unverified.

Until (3) is verified with an authorized account, the app must label the result **"signed in
(limited verification)"**, not "verified".

### 4.7 What the session does and does not unlock

`[F]` Every gated route returned empty or `400` even with a valid **anonymous** session (E18);
`[A]` a real account is necessary but not sufficient, because attestation is an independent gate.

| Surface | With an approved session | Still needs attestation? |
|---|---|---|
| Comments read | ✔ (already anonymous) | no |
| Feed sample | ✔ | no |
| Feed pagination / Following | likely | **yes** |
| Search results / profile grid | likely | **yes** |
| Likes / follows / comment posting | likely | **yes** + CSRF |
| Notifications / DMs | likely | **yes** |
| Playback | ✔ | no |

The app therefore keeps the capability map unchanged in kind: authenticated mode moves some rows
from "needs a session" to "needs attestation", not to "available". `[A]` This must be stated in the
UI; "signed in" is not "unlocked".

---

## 5. Why native credential forms are never an option

| Argument | Status |
|---|---|
| Collecting a TikTok password in a non-TikTok binary is mechanically indistinguishable from phishing | `[A]` |
| Passkeys are origin-bound: WebAuthn requires the relying-party ID `www.tiktok.com`; a native app cannot assert it | `[F]` (WebAuthn specification) |
| QR login still depends on TikTok's own page and session issuance | `[H]` |
| Consumer Terms prohibit incorporating the service into another program and automated access | `[F]` (E27) |
| A native form would put the project's users, and the project, at the centre of credential theft | `[A]` |

The isolated WebView exists precisely so that the **only** party that ever sees a credential is
TikTok's own page, over TikTok's TLS, in a browser engine the user can inspect. `[A]`

---

## 6. Legal position (summary; full analysis in `LEGAL_AND_COMPLIANCE.md` §18–§21)

`[F]` The consumer Terms of Service were fetched on 2026-12-14 (last updated 2025-12-01, E27). They
prohibit, among other things:

* reverse engineering or altering the Services;
* bypassing or circumventing access measures;
* **incorporating the Services into another program or product**;
* automated scripts or bot-like access;
* downloading or displaying TikTok Content without prior written consent.

`[F]` None of these is cured by using an isolated WebView. The login *interaction* is the part
closest to ordinary browser use; the *subsequent native client* is the part the terms target.

**Therefore:** authenticated mode is **not approved for public distribution**. It may be built and
tested as a private, non-distributed prototype after legal sign-off, and only for accounts the
tester controls. The default build stays anonymous. `[A]`

---

## 7. Decision summary

| Decision | Choice | Reference |
|---|---|---|
| Default identity | anonymous only | `ADR-0014` |
| Authenticated mode | opt-in, non-default, compile-time gated, consent-gated | `ADR-0015` |
| Login surface | per-account isolated WebView in a child process | `ADR-0015` |
| Credential entry | only inside TikTok's page; never native | §5 |
| Capture policy | identity allow-list; attestation deny-list | `ADR-0015` §4 |
| Storage | OS keyring, sealed, chunked; no plaintext | `ADR-0016` |
| Multi-account | one jar, one keyring entry, one cache namespace per account | `ADR-0016` |
| Session validation | native probe, three-valued, unverified until tested | §4.6 |
| Writes | still out of scope (attestation + CSRF) | `ACCESS_CONTROL_AND_LIMITATIONS.md` |
| Shipping gate | legal sign-off + authorized-account test evidence | `AUTHENTICATION_TEST_PLAN.md` §8 |

---

## 8. Confidence

| Claim | Confidence | Basis |
|---|---|---|
| Platform WebView APIs can enumerate HttpOnly cookies | **High** | vendor documentation (E31–E34) |
| A child-process WebView can isolate a profile per account | **High** | API documentation + reference precedent (E23) |
| Landing can be detected without injecting scripts | **High** for page events; **Medium** for cookie names | §4.6 |
| A captured session works for native requests | **Medium** | cookies are ordinary HTTP state `[A]`; TikTok binding unverified |
| A captured session unlocks gated routes | **Low** | attestation is independent (E18) |
| Login methods work inside WebView2/WKWebView/WebKitGTK | **Medium** | they are real browser engines; passkey/SSO provider behaviour unverified |
| Multi-account zero-bleed is achievable | **High** (engineering) | standard per-account isolation; tests pending |
| The mode is legally distributable | **Low / adverse** | E27 |

**What would falsify this design:** evidence that TikTok refuses all native requests made with a
WebView-issued session (then the mode is pointless), that the session is bound to browser-only
attestation that cannot be separated from identity cookies (then `ADR-0015` must be withdrawn), or
a legal opinion that the mode is prohibited (then it stops).

---

## Appendix A — V1 OAuth mechanics (retained)

The V1 document established, and this package still treats as correct:

1. **Four candidate strategies**: embedded `client_secret` (rejected), vendor broker (recommended
   for OAuth), embedded-WebView cookie harvest (then rejected; now re-scoped by `ADR-0015` as an
   opt-in, non-default, research-only mode with an identity-only capture policy), manual token
   paste (developer builds only).
2. **Token exchange** requires `client_key`, `client_secret`, `code`, `grant_type`,
   `redirect_uri`, and `code_verifier`; the secret cannot ship in a binary.
3. **Broker obligations**: never log tokens/codes/verifiers; bind `redirect_uri`; single-use codes;
   never expose the secret to the client; proxy refreshes, because refresh also needs the secret.
4. **Refresh lifecycle**: 2-hour access tokens; rotate the refresh token atomically; single-flight
   refresh with a generation counter; refresh early; never log tokens; revoke on sign-out.
5. **Loopback hardening** (measured in p01): bind `127.0.0.1:0`; static callback path; random
   `state` compared before `code`; single-use listener; reject non-callback paths without consuming
   the attempt; `Cache-Control: no-store`; never render the code; treat `ConnectionReset` as EOF;
   read until end of headers; ≤120 s timeout.
6. **Secret storage**: OS keyring only; refuse plaintext fallback; chunk large secrets.

These remain the requirements if OAuth is ever revisited. They are **not** the V2.1 design.

---

## Appendix B — Evidence used in this document

| Id | Evidence | Confidence |
|---|---|---|
| E14 | Anonymous cookies issued on first HTML contact (`ttwid`, `tt_csrf_token`, `tt_chain_token`) | F |
| E18 | Gated routes return empty/`400` even with an anonymous session | F |
| E23 | ytm-rs child-process WebView login, profile deletion, cookie handoff (design reference) | F |
| E27 | Consumer Terms of Service, fetched 2026-12-14 | F |
| E28 | TikTok Cookies Policy, fetched 2026-12-14 | F |
| E29 | TikTok Support: passkeys, 2SV, trusted devices | F |
| E30 | Google OAuth native-app guidance: embedded WebView disallowed | F |
| E31 | WebView2 cookie manager and user-data-folder documentation | F |
| E32 | Apple `WKHTTPCookieStore` documentation | F |
| E33 | WebKitGTK cookie manager / website data manager documentation | F |
| E34 | `wry` cookie and web-context API documentation | F |

Full index: `README.md` §2.

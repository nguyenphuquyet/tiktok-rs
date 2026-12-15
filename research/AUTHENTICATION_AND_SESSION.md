# Authentication and Session

> **V2.1 note (2026-12-14):** this document is the anonymous-session analysis that V2 was built on.
> For the Section 7 design — official OAuth vs. an opt-in, isolated-WebView web-session handoff,
> multi-account isolation, and the capture policy — read
> `AUTHENTICATION_ARCHITECTURE.md`, `ADR-0015` and `ADR-0016`. The stop line described here is
> unchanged for the **default** build; `ADR-0015` narrows it to "no capture in the default build"
> and gates an opt-in research mode.

Investigated: 2026-12-14. Scope: how TikTok Web establishes, persists and ends identity; what a
native client can do without bypassing anything; and where the honest stop line is.

No credentials, no accounts, no login attempt, no session extraction from any application was
performed. What follows is built from anonymous session behaviour (E14), hydration data (E08),
bundle/chunk inventory (E11), CSP frame/script host lists (E14), and ytm-rs source as a
reference pattern (E23).

---

## 1. Three identity layers, not one

| Layer | What it is | Evidence | Native client can… |
|---|---|---|---|
| **Anonymous identity** | `ttwid` + `wid`/`odinId`/`encryptedWebid` | E14, E08 | obtain it, persist it, use it (verified) |
| **Web session** | cookies + `csrfToken` after a real sign-in | E08; bundle `multi-account-controller`, `login-button` | only via a user-driven browser surface |
| **Developer/OAuth identity** | access token from `www.tiktok.com/v2/auth/authorize/` | V1 `TIKTOK_OFFICIAL_API.md` | loopback flow verified in V1 (p01) |

V1 discussed only the third. For a TikTok-Web-equivalent client the second is the relevant one,
and the first is what makes the client usable before any sign-in.

---

## 2. Anonymous session (verified)

**[F]** `GET https://www.tiktok.com/foryou` → `200`, and `Set-Cookie`:

```
ttwid=1%7C6jEb4rLa…%7C1797248348%7Cc2dcd727…; Domain=.tiktok.com; Path=/;
      Expires=+1y; HttpOnly; Secure; SameSite=None
tt_csrf_token=9IuUed9v-x_5X4CvMMCplxGlnvOzTMqNefco;
      path=/; domain=.tiktok.com; samesite=lax; secure; httponly
tt_chain_token=hi1k3vPPQPVYtg8oNjy5Rg==;
      path=/; expires=+6mo; domain=.tiktok.com; secure; httponly
```

And the page's `app-context` contains a matching-or-distinct `csrfToken` (30 chars), plus
`wid`, `odinId`, `webIdCreatedTime`, `encryptedWebid` (E08).

Established facts:

1. **No sign-in is required** to receive an identity; it is issued on first HTML contact.
2. **The identity is transport-usable**: with these cookies, and even without them, comment and
   suggestion routes answered (E15–E17).
3. **The token is opaque and server-signed**; `ttwid` uses a `1|b64url|epoch|hex` envelope.
4. **Nothing about it is a credential** in the user-account sense; it identifies a browser, not a
   person.

**[A]** Consequences for design: the client should have an explicit `AnonymousIdentity` state that
is persisted, resettable, and clearly labelled in the UI ("not signed in"), so that no code path
accidentally presents anonymous data as personal data.

---

## 3. Sign-in surfaces the web client actually offers

**[F]** from chunks and CSP (E11, E14):

| Method | Evidence |
|---|---|
| Email/username + password | `login-button`, `login-vmok-side-effect-island` chunks |
| QR code (scan with logged-in phone) | `qrcode-react` chunk; i18n `ttWeb_loginPopup_scanQR_desc`, `ttWeb_loginPopup_QRcode` |
| Passkeys / WebAuthn | `passkey-popup-side-effect-island`, `loadPasskeyManagement` chunks; i18n `AccountSecurity_passkeysOnWeb_*` |
| Google | CSP `frame-src accounts.google.com`, `script-src accounts.google.com` |
| Apple | CSP `appleid.apple.com`, `appleid.cdn-apple.com` |
| Facebook | CSP `www.facebook.com`, `connect.facebook.net` |
| LINE / Kakao | CSP `access.line.me`, `*.kakao.com`, `developers.kakao.com` |
| Spotify link (not sign-in) | `oauth-spotify` chunk |
| Multi-account switching | `multi-account-controller` chunk |
| Age/region gates | `br-u13-math-gate-modal-impl`, `au-u16-service-core` chunks |

**[A]** Five distinct interactive credential flows, at least three of which are third-party
OAuth/WebAuthn surfaces that **cannot** be reimplemented natively without becoming a phishing
surface or a relying party. This is the crux of the authentication problem.

---

## 4. Why a native password form is the wrong answer

1. **It is credential handling.** Collecting a TikTok password in a non-TikTok binary is
   indistinguishable, mechanically, from phishing; it also violates the vendor-relationship the
   project depends on (`SECURITY_RESEARCH.md` S12, `LEGAL_AND_COMPLIANCE.md` §9).
2. **Passkeys cannot be reimplemented** — WebAuthn requires the *origin* `www.tiktok.com` as the
   relying-party ID; a native app on `tiktok-rs://` cannot assert it.
3. **QR login** is the one flow that is conceptually transferable: the client displays a QR that
   the user scans in the real TikTok app, and the resulting session materialises server-side.
   **[U]** Whether the QR handshake can be driven by a native client without the web page's
   attestation parameters — not tested, and it sits on the access-control boundary.

---

## 5. The two legitimate architectures

### 5.1 User-driven browser surface (the only acceptable route to authenticated features)

The client opens a **real webview or the system browser** at TikTok's own sign-in page. The user
sees TikTok's UI, TikTok's TLS, TikTok's passkey prompt. The client never sees a password.

Two variants:

* **(a) OAuth code flow** (V1 p01, verified): loopback listener + PKCE; token exchange needs a
  broker for `client_secret`. Gives officially scoped tokens, not a web session.
* **(b) Web-session capture** (ytm-rs pattern, E23): a webview navigates to tiktok.com, the user
  signs in, the client reads the resulting cookies (`ttwid`, `sessionid`-class, csrf) and uses
  them for web routes.

Variant (b) is the only path to *TikTok-Web-equivalent authenticated behaviour*, and it is the
pattern ytm-rs uses for Google/Spotify (`src/login.rs`: child process, `tao` + `wry`, waits for a
landing URL, harvests HttpOnly cookies, separate profile dir). Its technical viability is proven
for YouTube/Spotify; for TikTok it is **materially harder** because the WAF and attestation sit
in front of the same domain.

**V2 does not recommend shipping (b) by default, and this research package does not approve it.**
Reasons:

* It transfers a *person's* session into a third-party binary, which raises the risk profile from
  "reads public data" to "holds account credentials" (`SECURITY_RESEARCH.md` S12).
* ToS analysis is adverse (`LEGAL_AND_COMPLIANCE.md` §2.4).
* It is unnecessary for the three features that are already fully feasible.

### 5.2 No authenticated mode

Ship the anonymous client: feed sample, playback, comments read, profile metadata read. Be
explicit in the UI. This is the only architecture with no credential surface at all.

---

## 6. What the session enables, by layer

| Capability | Anonymous | Web session | Attestation also needed? |
|---|---|---|---|
| `/foryou` SSR sample | ✔ verified | ✔ | no |
| Profile SSR | ✔ (intermittent) | ✔ | no |
| Comments read | ✔ verified | ✔ | no |
| Search suggestions | ✔ (default list) | likely personalised | **[U]** |
| Feed pagination | ✘ | likely ✔ | **yes** (empty without it) |
| Search results | ✘ | likely ✔ | **yes** |
| Profile video grid | ✘ | likely ✔ | **yes** |
| Item detail API | ✘ | likely ✔ | **yes** |
| Like / follow / comment write | ✘ | ✔ | **yes** (and CSRF) |
| "Following" feed | ✘ | ✔ (requires follow graph) | **yes** |
| Notifications | ✘ | ✔ | **yes** |

**[A]** The session is **necessary but not sufficient**: every gated route returned emptiness
even though a valid anonymous session existed. The signature layer is an independent gate.

---

## 7. Session lifecycle and failure modes

Observed/derived:

* **[F]** `ttwid` lives 1 year; `tt_chain_token` 6 months.
* **[F]** Pages are `Cache-Control: no-store`; session state is therefore always fresh.
* **[F]** A challenged response is `200`, so **expiry and challenge look like success** to a naive
  client. The client must classify by the 1,462-byte signature (E01).
* **[A]** If `ttwid` is deleted, the next HTML request issues a new one; the identity is
  regenerable, so losing it is not fatal.
* **[U]** Authenticated session TTL, refresh semantics, and logout endpoint behaviour — none
  observable without an account. Bundle names imply `/passport/…` and `/logout` routes, but these
  were **not** probed.

---

## 8. Logout

**[A]** For an anonymous client, "logout"/"reset identity" means discarding the cookie jar and
clearing cached state; that is fully implementable and should be explicit in the UI.

**[U]** Server-side logout for an authenticated web session (session revocation) — unknown
without an account.

---

## 9. Security requirements that follow

1. Cookies live in an OS keychain or an encrypted store, never in a plaintext config file
   (V1 `SECURITY_REVIEW.md` S-series, carried forward).
2. `HttpOnly` cookies must never be logged; redact `ttwid` to a stable prefix hash.
3. A webview used for sign-in must be a **separate, disposable profile directory**, cleared on
   sign-out (ytm-rs precedent, E23).
4. No code path may accept a password, TOTP code, passkey assertion, or CAPTCHA answer *typed by
   the user into our UI*.
5. Any challenge page encountered by a client request must be reported as `ChallengeRequired`,
   never retried with altered parameters.

---

## 10. Conclusions

* A native client **can** hold a stable anonymous identity, and that identity is enough for the
  verified feature set. This is the recommended default.
* A native client **cannot** natively perform TikTok sign-in without either (a) hosting TikTok's
  own page in a browser surface, or (b) reimplementing credential collection — which is
  prohibited. Option (a) is the only acceptable route to authenticated features.
* Even with a session, gated routes remain gated by attestation. Session ≠ access.
* The **honest product statement** is: "works signed-out for feed sample, playback, comments and
  profile metadata; sign-in enables more only if the user completes TikTok's own flow, and even
  then some surfaces remain unavailable without the web client's attestation."

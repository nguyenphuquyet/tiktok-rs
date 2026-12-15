# TikTok Authentication — Deep Dive

**Investigated:** 2026-12-14. **Method:** public bundles and i18n strings, public support
documentation, the cookie policy, public cookie observations, and the platform WebView
documentation. **No account was used, no login was attempted, and no credential was entered.**

**Status:** design evidence. Every row is marked with a confidence level; nothing in this document
is presented as an end-to-end verified login flow.

Legend: **[F]** observed fact · **[A]** inference · **[H]** hypothesis · **[U]** unverified ·
**[X]** external claim, not verified by us.

---

## 1. What "authentication" means for TikTok Web

TikTok Web has **three** identity layers, and only the third is a person:

| Layer | Artefact | Established by | Native client |
|---|---|---|---|
| Device identity | `ttwid`, `tt_chain_token`, `tt_csrf_token` | first HTML response (E14) | already holds it (anonymous mode) |
| Web session | `sessionid`-class cookies + CSRF state | a completed sign-in on `www.tiktok.com` | only via a user-driven browser surface |
| Account authorisation | server-side permissions | the account, its region, its age, its settings | not visible to the client at all |

`[F]` The first layer is issued without any sign-in and was observed live (E14). `[A]` The second is
the layer the product needs for personalisation and writes. The third is not a client concern; it
is enforced server-side and surfaces only as HTTP outcomes.

**Critical distinction, carried from V2:** a web session does **not** remove the attestation gate
(E18). The client must not present "signed in" as "everything works".

---

## 2. Sign-in methods the web client offers

`[F]` All rows below are evidenced by chunk names, i18n keys, or CSP hosts in the public bundles
(E11, E14). Whether each method **renders and completes inside a desktop WebView** is a separate
column and is mostly unverified.

| Method | Evidence | Inside isolated WebView | Notes |
|---|---|---|---|
| E-mail / username + password | `login-button`, `login-vmok-side-effect-island` chunks (E11) | **likely** `[H]` | the baseline method; requires no third party |
| Phone + password | same login chunks; phone tab in i18n | **likely** `[H]` | region-dependent |
| Phone / e-mail + one-time code | login i18n; support 2SV page (E29) | **likely** `[H]` | may be the primary flow in some regions |
| QR code, scanned by a signed-in phone | `qrcode-react` chunk; i18n `ttWeb_loginPopup_scanQR_desc`, `ttWeb_loginPopup_QRcode` (E11) | **likely** `[H]` | the phone does the credential work; desktop never sees one |
| Passkey / WebAuthn | `passkey-popup-side-effect-island`, `loadPasskeyManagement` chunks (E11); support page (E29) | **unverified** `[U]` | support page frames passkeys around Android/iOS; desktop-web availability unverified |
| Google | CSP `accounts.google.com` (E14) | **blocked** `[F]` | Google returns `disallowed_useragent` for embedded WebViews (E30) |
| Apple | CSP `appleid.apple.com` (E14) | **unknown** `[U]` | Apple's embedded-webview policy and TikTok's flow are untested |
| Facebook | CSP `www.facebook.com`, `connect.facebook.net` (E14) | **unknown** `[U]` | provider terms and popup behaviour untested |
| LINE / Kakao | CSP `access.line.me`, `*.kakao.com` (E14) | **unknown** `[U]` | region-specific |
| Age / region gate | `br-u13-math-gate-modal-impl`, `au-u16-service-core` chunks (E11) | **user-handled** `[F]` | may appear before or after login |

### 2.1 The Google consequence

`[F]` Google's native-app OAuth documentation states that embedded `WKWebView` authorization
returns `disallowed_useragent`, and that the system browser must be used (E30). This has a hard
consequence for the design:

* **Inside the isolated WebView:** "Continue with Google" will fail or be refused.
* **In the system browser:** the login succeeds, but the session lands in the **system browser's**
  cookie store, which the app cannot and must not read.

So Google sign-in is **not compatible** with handoff unless the user authenticates TikTok by a
method that completes in the app's own WebView. The UI must say so plainly rather than fail
silently. `[A]`

### 2.2 The passkey consequence

`[F]` TikTok's passkey support page lists Android 9+ and iOS/iPadOS 16+ requirements and a
device-bound key (E29). `[A]` This reads as a **mobile** feature. `[U]` Whether TikTok Web offers
passkey sign-in on desktop, and whether WebView2/WKWebView/WebKitGTK expose a usable platform
authenticator, is untested.

Design response: never depend on passkeys. Offer password/phone/QR as the primary path; if TikTok's
page offers a passkey and the platform supports it, the user may use it. `[A]`

### 2.3 Two-step verification and device trust

`[F]` TikTok supports 2SV by SMS, e-mail, authenticator app, and password, plus trusted devices
(E29). `[A]` Consequences:

* A login inside a **fresh** WebView profile is a new device and may trigger 2SV every time.
* Reusing a profile would preserve trust but keeps a second copy of the session on disk; the design
  rejects that (`SESSION_MANAGEMENT_DESIGN.md` §6).
* The user must complete 2SV **in the WebView**. The native app only waits, with a visible
  "finish signing in in this window" state. `[A]`

This is the main UX cost of the disposable-profile decision, and it is accepted deliberately.

---

## 3. Cookie inventory

`[F]` Only three cookie names are documented by TikTok itself: `ttwid` (1 year), `sid_tt`
(2 months, login/status), and the policy's general categories (E28). `[X]` The rest come from
public observations of signed-in browser jars. They are **hypotheses to be confirmed with
authorized accounts**, not facts.

### 3.1 Identity / session allow-list (candidate)

| Cookie | Role (hypothesis) | Class | Confidence | Capture |
|---|---|---|---|---|
| `sessionid` | primary web session id | identity | `[X]` widely observed | **yes** |
| `sessionid_ss` | session id variant | identity | `[X]` | **yes** |
| `sid_tt` | login/status session id; 2-month retention | identity | `[F]` name/retention (E28); value unobserved | **yes** |
| `sid_guard` | session guard/metadata | identity | `[X]` | **yes** |
| `uid_tt` | user id | identity | `[X]` | **yes** |
| `uid_tt_ss` | user id variant | identity | `[X]` | **yes** |
| `tt_csrf_token` | CSRF token for web writes | identity-adjacent | `[F]` (E14) | **yes** |
| `passport_csrf_token` | CSRF token for passport routes | identity-adjacent | `[X]` | **yes** |
| `ttwid` | device id; 1 year | device | `[F]` (E14/E28) | **yes** |
| `tt_chain_token` | chained device token; 6 months | device | `[F]` (E14) | **yes** |
| `store-idc` | data-centre routing | routing | `[X]` | **yes** |
| `tt-target-idc` | data-centre routing | routing | `[X]` | **yes** |
| `odin_tt` | internal device/session token | device | `[X]` | **defer** |
| `sid_ucp_v1` | consent-platform token | OAuth/profile | `[X]` | **defer** |
| `ssid_ucp_v1` | consent-platform token | OAuth/profile | `[X]` | **defer** |
| `cmpl_token` | compliance token | compliance | `[X]` | **defer** |

"Defer" means excluded from the default snapshot and added only if a test proves the session does
not work without it, with the role recorded.

### 3.2 Attestation / WAF deny-list (never captured)

| Cookie / value | Why it is excluded | Confidence |
|---|---|---|
| `msToken` | described externally as a signing-related token (E22) | `[X]` |
| `_abck`, `bm_sz`, `bm_sv`, `ak_bmsc` | Akamai Bot Manager state / clearance | `[X]` |
| `s_v_web_id` | browser fingerprint identifier | `[X]` |
| `X-Bogus`, `X-Gnarly` | request signature parameters, headers not cookies (E22) | `[X]` |
| `dd9808` challenge state | WAF proof-of-work artefact (E01) | `[F]` reference |
| any cookie named by the WAF fixture | clearance | `[F]` classifier |

`[A]` Capturing these would make the native client a replay vehicle for the very layer `ADR-0011`
declares a hard stop. The deny-list is therefore a **policy invariant**, not a tuning knob. A
build that captures a deny-listed cookie must fail CI (`SECURITY_RESEARCH.md` §5).

### 3.3 What is *not* captured at all

`[A]` The WebView profile also contains:

* `localStorage` / `sessionStorage` (UI state, experiment buckets, possibly device trust markers);
* IndexedDB (multi-account controller state, drafts);
* the HTTP cache and service-worker state;
* the browser's own encrypted cookie database.

None of it is read. The handoff is **cookies only**, filtered by §3.1. `[A]` This deliberately
throws away state TikTok may use for device trust; the cost is more 2SV prompts, and the benefit is
a smaller, auditable capture surface.

---

## 4. Login surfaces and route evidence

| Surface | Evidence | Confidence | Use in design |
|---|---|---|---|
| `https://www.tiktok.com/login` | conventional route; login chunks exist | `[H]` route | candidate entry point; verify at runtime |
| `https://www.tiktok.com/` with a login modal | `login-button` chunk, modal i18n | `[H]` | fallback: open root, let the user click |
| `/passport/...` routes | bundle strings | `[U]` | never call directly; TikTok navigates |
| `/foryou` after login | E02, E08 | `[F]` page; `[U]` signed-in shape | landing target / probe |
| `/logout` | bundle implied | `[U]` | not used by default (§7) |
| third-party hosts in CSP | E14 | `[F]` hosts | navigation allow-list only |

**Design rule:** the client navigates **once** to a TikTok-controlled entry URL and then never
drives the page. It does not script clicks, fill fields, or inject DOM queries. It observes
page-load events and the cookie store. Anything else would be automation of the login flow, which
the mission and `ADR-0011` prohibit. `[A]`

---

## 5. Session artefacts after a successful login

`[H]` A completed web login is expected to produce:

1. a set of `Set-Cookie` headers on `.tiktok.com` (identity + attestation, §3);
2. a server-side session record with an idle/absolute lifetime;
3. an updated app-context in the next SSR page (`csrfToken`, user identity fields);
4. possibly a "trusted device" record keyed to browser state.

`[F]` Only (1) is mechanically accessible to the host application. (3) is partially observable in
HTML. (2) and (4) are server-side and invisible.

`[U]` Whether the native client can *use* (1) without (2)/(4) is the central unknown. It is
plausible: cookies are ordinary HTTP state. It is equally plausible that TikTok binds the session
to device signals refreshed by JavaScript. The test plan exists to answer this.

---

## 6. Expiration, rotation, and revocation

| Event | Evidence | Confidence | Client behaviour |
|---|---|---|---|
| `sid_tt` retained 2 months | cookie policy (E28) | `[F]` | persist until expiry, re-probe periodically |
| `ttwid` retained 1 year | cookie policy (E28) | `[F]` | persist with anonymous identity |
| `tt_chain_token` 6 months | E14 | `[F]` | persist |
| Password change signs out other devices | support page (E29) | `[F]` | expect `Expired`; prompt re-auth |
| Server-side idle timeout | not documented | `[U]` | detect via probe, not assumption |
| Refresh without re-login | no evidence | `[U]` | do **not** implement token refresh; cookies are not refreshable by the client |
| Logout endpoint behaviour | not probed | `[U]` | local logout guaranteed; remote best-effort (§7) |

**Important:** there is no refresh token in this model. When the cookies stop working, the only
remedy is a new user-driven login. `[A]` Any design that "refreshes" by calling an endpoint is
inventing an auth flow and is out of scope.

---

## 7. Logout

Two different operations must not be conflated:

| Operation | Guarantee | Mechanism |
|---|---|---|
| **Local sign-out** | always | delete keyring entry, zero in-memory jar, delete per-account cache, mark account `SignedOut` |
| **Server-side revocation** | **not guaranteed** | unknown endpoint; no cookie injection into a WebView |

`[A]` The design guarantees local sign-out and is honest about remote revocation. It does **not**
re-open a WebView and inject the captured cookies to click "log out": that would recreate a browser
session from stored secrets, which is exactly the pattern the project avoids.

`[F]` TikTok exposes "log out of all devices" in account settings (E29 context). The UI links to it
so the user can revoke remotely themselves.

---

## 8. What is verified, and what is not

| Claim | Status |
|---|---|
| Anonymous identity is issued without login | **verified** (E14) |
| Web login offers password, phone, QR, passkey, and third-party providers | **bundle-verified** (E11/E14) |
| Google blocks embedded WebViews | **documented** (E30) |
| Desktop WebView APIs expose HttpOnly cookies | **documented** (E31–E34) |
| `sid_tt` exists and is retained 2 months | **documented** (E28) |
| The full signed-in cookie set | **unverified** `[X]` |
| A WebView login completes inside WebView2/WKWebView/WebKitGTK for TikTok | **unverified** `[U]` |
| A captured session works for native HTTP requests | **unverified** `[H]` |
| A captured session unlocks any gated route | **unverified, and doubted** (E18) |
| Session TTL, idle timeout, rotation | **unverified** `[U]` |
| Server-side logout | **unverified** `[U]` |
| QR and 2SV flows complete in a desktop WebView | **unverified** `[H]` |
| Passkey login on desktop web | **unverified, possibly absent** `[U]` |

---

## 9. Design conclusions

1. **The mechanism is ordinary; the unknowns are contractual and behavioural.** Cookies are HTTP
   state and platform WebViews expose them. What is unknown is whether TikTok accepts a native
   client holding them, and whether the law allows it.
2. **Isolation is non-negotiable.** A per-login, per-account, disposable profile is the only way to
   keep accounts from bleeding into each other and to keep the browser's state off disk.
3. **The login window must be dumb.** It renders TikTok's page and reports page-load events plus a
   cookie store. It must not script the page, read the DOM, or touch a challenge.
4. **The capture must be identity-only.** Attestation artefacts are excluded by policy; the cost is
   that some authenticated requests remain challenged.
5. **"Signed in" must be a limited, honest state** until an authorized account proves otherwise.

---

## 10. Evidence

E11, E14, E18, E22, E23, E27, E28, E29, E30, E31, E32, E33, E34 — defined in `README.md` §2.

# ADR-0015 — Isolated WebView Session Handoff (opt-in, non-default)

**Status:** **Proposed** — research and design only. Not approved for implementation or
distribution. Requires human acceptance, legal sign-off, and authorized-account evidence.
**Date:** 2026-12-14
**Deciders:** architecture research; product owner; legal counsel (required)
**Related:** `ADR-0011` (attestation boundary), `ADR-0014` (anonymous-first), `ADR-0016`
(multi-account), `AUTHENTICATION_ARCHITECTURE.md`, `LOGIN_FLOW_ARCHITECTURE.md`,
`SESSION_MANAGEMENT_DESIGN.md`, `AUTHENTICATION_SECURITY_REVIEW.md`,
`LEGAL_AND_COMPLIANCE.md` §18–§21

---

## Context

The mission's Section 7 asks for the TikTok Web login and session experience "as closely as
technically and legitimately possible", with a hard constraint: **all credential entry and
interactive verification happen inside a dedicated, isolated browser/WebView; native Rust never
renders credential forms; after login the session is captured, the WebView is closed, and the app
runs natively.**

Three facts frame the decision:

1. `[F]` TikTok Web offers password, phone, QR, passkey, and third-party provider sign-in (E11,
   E14), and issues a browser session after a successful flow.
2. `[F]` Platform WebView APIs expose HttpOnly cookies to the host application — WebView2
   `GetCookies`/`IsHttpOnly` (E31), `WKHTTPCookieStore.getAllCookies` (E32), WebKitGTK
   `get_all_cookies` (E33), abstracted by `wry` (E34).
3. `[F]` A captured web session does **not** remove the attestation gate: gated routes returned
   empty/`400` even with a valid anonymous session (E18), and `ADR-0011` forbids reproducing the
   signing layer.

`ADR-0014` currently rejects cookie capture outright and keeps the client anonymous. Section 7 is a
deliberate change of direction: research an **opt-in, non-default** authenticated mode without
making it the shipping default and without weakening the attestation boundary. This ADR reconciles
the two rather than silently reversing `ADR-0014`.

The legal position is adverse: `[F]` the consumer Terms prohibit incorporating the Services into
another program and automated access (E27). That is a gate on distribution, not on research; it is
recorded here and cannot be engineered away.

---

## Decision

**Add an opt-in, compile-time-gated authenticated mode that performs sign-in in a disposable,
per-account WebView child process, captures only session-identity cookies, stores them in the OS
keyring, and runs the client natively afterwards.**

The mode is governed by these rules:

1. **Default stays anonymous.** `ADR-0014` is unchanged for shipping. The authenticated mode is
   behind `--features auth-webview`, off in release default builds.
2. **One credential surface: TikTok's own page.** The native UI contains no password, phone, code,
   cookie-paste, or QR input. The app never receives typed credential values.
3. **Child process, fresh profile.** The login window runs as `tiktok-rs auth-login` in a separate
   process with a per-login profile directory under the app data root. The directory is deleted on
   success, cancel, timeout, and normal error, and swept on next start.
4. **Identity-only capture.** A compiled-in allow-list (session id, user id, CSRF, `ttwid`,
   `tt_chain_token`, routing) is captured. A deny-list (`msToken`, `_abck`, `bm_sz`, `bm_sv`,
   `ak_bmsc`, `s_v_web_id`, any signing/clearance artefact) is **never** captured. OAuth/profile
   tokens (`sid_ucp_v1`, `ssid_ucp_v1`, `cmpl_token`) are deferred until a test proves need.
5. **No attestation replay.** The WebView may execute TikTok's JavaScript during login because it
   is a browser doing what a browser does. The native client never imports, replays, or refreshes
   clearance or signing state. `ADR-0011` is intact.
6. **No page automation.** The child navigates to one TikTok URL, observes page-load events and the
   cookie store, and does nothing else: no DOM queries, no `evaluate_script`, no click/field
   automation, no challenge interaction.
7. **Keyring only.** The snapshot is sealed in the OS keyring (chunked, meta-last commit). No
   plaintext file, no SQLite copy, no export. Keyring unavailable ⇒ fail closed or explicit
   session-only mode.
8. **Engine dies with the handoff.** No browser engine remains after login; the native app uses
   reqwest, SQLite, and the native media pipeline, exactly as in anonymous mode.
9. **Writes remain out of scope.** A session plus CSRF plus attestation is still required for
   writes; the mode does not attempt them.
10. **Honest states.** The UI distinguishes `Authenticated`, `Limited`, `ChallengeRequired`,
    `Expired`, `Cancelled`, and `AccessControlled`. "Signed in" is never presented as "unlocked".

---

## Consequences

**Positive**

* Satisfies Section 7's mechanism without a native credential surface or a persistent browser.
* Keeps the default client's threat model unchanged (`ADR-0014`).
* Makes the capture policy explicit, testable, and CI-enforced.
* Gives the product a real path to personalized surfaces **if** TikTok ever changes the gate or a
  partner agreement exists.
* Reuses a proven child-process pattern (E23) rather than inventing a browser host.

**Negative**

* Adds a large new attack surface: a live authenticated browser page, a privilege-bearing child, and
  a password-equivalent secret at rest.
* Does not unlock most gated routes today (E18); user expectation must be managed.
* Disposable profiles mean repeated 2SV prompts and possible account lockout (A29).
* Third-party sign-in is partially incompatible: Google blocks embedded WebViews (E30), and system
  browser login cannot hand off.
* Legal exposure is **existential for distribution** (E27); the mode cannot ship publicly without
  counsel.
* Adds two crates, a platform matrix, and a keyring dependency to the workspace.

**Neutral**

* The login window is a second GUI process; packaging and crash handling must account for it.
* `wry`/`tao` versions are pinned and audited; the default build does not link them.

---

## Alternatives considered

| Alternative | Verdict |
|---|---|
| **Keep anonymous only** | Safe, but does not answer Section 7; retained as the default, not the ceiling |
| **System browser + OAuth loopback** | Official, but no web session and no web-equivalent scopes; cannot hand off from the system browser's cookie store |
| **Persistent embedded WebView** | Rejected: becomes a browser wrapper, keeps a session on disk, violates "no WebView as primary UI" |
| **Native credential form** | Rejected: phishing-shaped, prohibited, and cannot do passkeys/SSO |
| **Manual cookie paste** | Rejected: credential handling, unverifiable provenance, log risk |
| **Whole-jar capture (reference pattern)** | Rejected: imports attestation/WAF state and crosses `ADR-0011` |
| **Keep the login profile for re-auth** | Rejected: a second session copy on disk for a convenience that 2SV already limits |

---

## Boundary reconciliation (with `ADR-0011` and `ADR-0014`)

* `ADR-0011` forbids **reproducing or replaying** the attestation layer. This ADR captures
  **identity** cookies only and explicitly excludes every attestation artefact. The WebView's
  internal use of TikTok's own JavaScript during login is ordinary browser behaviour, not a native
  client reproducing the layer.
* `ADR-0014` forbids **shipping** a cookie-capture default. This ADR keeps the default anonymous and
  makes the capture opt-in, feature-gated, and legally gated. `ADR-0014` is amended to point here,
  not deleted.
* A challenge encountered by a native request remains terminal (`ChallengeRequired`). The app may
  re-open the login window **for the user**, but it does not extract clearance from it.

---

## Gates before implementation

| Gate | Requirement |
|---|---|
| G1 | Human accepts this ADR and `ADR-0016` |
| G2 | Legal sign-off for the intended (private, non-distributed) use |
| G3 | Authorized test accounts with written consent |
| G4 | p05 (handoff) and p06 (keyring) prototypes pass |
| G5 | `AUTHENTICATION_SECURITY_REVIEW.md` AG1–AG8 closed |
| G6 | CI boundary greps scoped to `crates/auth-webview` and tested |

No gate may be waived by engineering alone.

---

## Evidence

* `[F]` Platform cookie APIs expose HttpOnly cookies: E31, E32, E33, E34.
* `[F]` Child-process WebView login and profile deletion precedent: E23.
* `[F]` TikTok login methods and provider hosts: E11, E14.
* `[F]` Google blocks embedded WebViews: E30.
* `[F]` Gated routes remain gated with a session: E18.
* `[F]` Consumer Terms are adverse: E27.
* `[F]` Session cookie retention: E28.

---

## Revisit triggers

* TikTok publishes a desktop OAuth or partner flow with web-equivalent scopes.
* A partner agreement authorises session use.
* TikTok changes cookie APIs or blocks WebView logins.
* A legal opinion prohibits the mode in the target jurisdiction.
* Evidence that a captured session cannot make any native request (mode is pointless).

Any of these re-opens this ADR; none of them is resolved by loosening the capture policy.

# Login Flow Architecture

**Status:** design only; no code. The flow is opt-in and gated (`ADR-0015`). The default build has
no login surface at all.

**Scope:** the process/window choreography, state machine, platform behaviour, success detection,
cancellation, and failure handling for the isolated WebView login. Credential handling policy is in
`AUTHENTICATION_ARCHITECTURE.md` §5; storage is in `SESSION_MANAGEMENT_DESIGN.md`.

---

## 1. Actors

| Actor | Responsibility | Must never |
|---|---|---|
| **Main process** (`tiktok-rs`) | UI, consent, spawn/kill, probe, run native requests | render a credential field; read the WebView's memory; log a cookie |
| **Login child** (`tiktok-rs auth-login`) | window, WebView, page-load observation, cookie enumeration, policy filtering, keyring write | script the page; solve/observe a challenge; write a file; log values |
| **TikTok page** | all credential entry and interactive verification | trust the host application |
| **OS keyring** | sealed session storage | be optional for the *default* authenticated path |
| **Session store (SQLite)** | non-secret account metadata and per-account caches | store a cookie or token |

`[A]` Splitting the actor list this sharply is what keeps the "native client never sees a
credential" claim true in the code, not just in the documentation.

---

## 2. Process model

```
main process                          login child (one per login)
────────────                          ────────────────────────────
ui: "Sign in"                          
  │ consent sheet                      
  ├─► AccountRegistry.reserve(id)       
  ├─► spawn current_exe()               
  │     auth-login --account <uuid> ──► tao EventLoop (platform main thread)
  │     --profile <dir>                 wry WebView (fresh profile)
  │     [--session-only]                navigates to TikTok
  │                                     observes load events + cookie store
  │                                     applies CookiePolicy
  │                                     seals snapshot → keyring
  │◄── status frame (pipe) ───────────── exits
  ├─► kill after grace period (cancel)
  ├─► delete profile directory
  ├─► SessionStore.load(account)
  ├─► SessionProbe (native GET /foryou, WAF-classified)
  └─► ui: Authenticated | Limited | Expired | ChallengeRequired
```

`[F]` The reference implementation uses a child process because two event loops in one process
crashed, and because process exit returns WebView memory to the OS (E23). Both reasons apply here.

**One login at a time.** The registry serialises logins; a second request queues. `[A]` Two
simultaneous WebView profiles would double the fingerprint surface and complicate cancellation for
no UX benefit.

---

## 3. State machine

```
                  ┌───────────┐
                  │ Anonymous │◄──────────────────────────────┐
                  └─────┬─────┘                               │
        user opts in    │                                     │
                        ▼                                     │
                 ┌─────────────┐   spawn fails   ┌───────────┴──────┐
                 │ AuthPending │────────────────►│ Failed(WebView)  │
                 └─────┬───────┘                 └──────────────────┘
                       │ child running
                       ▼
                ┌──────────────┐  user closes / timeout
                │ AwaitingUser │────────────────► Cancelled
                └──────┬───────┘
                       │ session cookie + landing event
                       ▼
                ┌──────────────┐  no strong cookie
                │  Handoff     │────────────────► Failed(NoSessionCookie)
                └──────┬───────┘
                       │ snapshot sealed
                       ▼
                ┌──────────────┐  challenge      ┌──────────────────┐
                │  Probing     │────────────────►│ ChallengeRequired │
                └──────┬───────┘                 └────────┬─────────┘
                       │                                  │ user retries
        ┌──────────────┼──────────────┐                   └──► AuthPending
        ▼              ▼              ▼
 ┌────────────┐ ┌────────────┐ ┌─────────────┐
 │Authenticated│ │  Limited   │ │  Expired    │
 └──────┬─────┘ └─────┬──────┘ └──────┬──────┘
        │             │               │
        └─────────────┴───────┬───────┘
                              ▼
                        ┌───────────┐
                        │ SignedOut │
                        └───────────┘
```

State definitions:

| State | Meaning | UI |
|---|---|---|
| `Anonymous` | no account; default | normal app, no account chip |
| `AuthPending` | child spawning | modal with Cancel |
| `AwaitingUser` | window open, user acting | "Finish signing in in the TikTok window" |
| `Handoff` | window closed, snapshot being sealed | brief spinner, ≤2 s expected |
| `Probing` | native request validating the session | "Checking your session…" |
| `Authenticated` | probe found a user identity | account chip, normal app |
| `Limited` | cookies present, probe inconclusive | "Signed in (limited verification)" |
| `ChallengeRequired` | probe hit a WAF/CAPTCHA challenge | explanation; no retry loop |
| `Expired` | probe says session invalid | "Session expired — sign in again" |
| `Cancelled` | user closed the window | back to previous state |
| `SignedOut` | local sign-out completed | back to anonymous slot |
| `Failed(class)` | typed failure | actionable message; never a raw page dump |

**Invariant:** `ChallengeRequired` and `Expired` are different states. A `200` 1,462-byte WAF stub
is a challenge, not an expiry (E01). A redirect to a login route is an expiry. Empty/`400` on a
gated route is `AccessControlled`, not either. `[A]`

---

## 4. Sequence: successful password + 2SV login

```
User        Main              Child             TikTok            Keyring
 │  click    │                 │                  │                 │
 ├──────────►│ consent sheet   │                  │                 │
 │  accept   │                 │                  │                 │
 ├──────────►│ spawn ─────────►│                  │                 │
 │           │                 │ navigate ───────►│                 │
 │           │                 │                  │ login page      │
 │  type password into TikTok's page (main never sees it)            │
 │           │                 │◄── Set-Cookie ───│                 │
 │           │                 │ 2SV challenge    │                 │
 │  enter code into TikTok's page                                    │
 │           │                 │◄── Set-Cookie ───│                 │
 │           │                 │ landing event    │                 │
 │           │                 │ enumerate jar    │                 │
 │           │                 │ filter policy    │                 │
 │           │                 │ seal ────────────────────────────►│
 │           │◄── status ──────│                  │                 │
 │           │ delete profile  │ exit             │                 │
 │           │ load snapshot ──────────────────────────────────────┤
 │           │ GET /foryou ────────────────────────────────────────►│ (native)
 │           │ classify: HTML + user identity                      │
 │◄─ chip ───│                 │                  │                 │
```

Timing budget `[A]`: spawn ≤ 10 s; first paint ≤ 30 s on a warm WebView2 runtime; handoff ≤ 2 s;
probe ≤ 15 s. A cold WebView2 runtime install can take longer on first ever launch; that is a
first-run cost, not a per-login cost.

---

## 5. Sequence: failure and cancellation

```
Cancel:   user closes window ─► child exits Cancelled ─► parent deletes profile
          ─► no keyring write ─► state returns to previous

Timeout:  total > 10 min ─► parent asks child to close ─► 5 s grace ─► kill
          ─► Cancelled(timeout) ─► profile deleted

Crash:    child exits non-zero without status ─► Failed(child_crash)
          ─► profile deleted ─► no partial keyring entry (write is atomic)

No cookie: landing event seen but no strong cookie ─► Failed(NoSessionCookie)
          ─► profile deleted; user may retry

Challenge: probe classifies Challenge ─► ChallengeRequired
          ─► no automatic retry; "Sign in again" is a user action

Keyring unavailable:
          • default: fail closed, Failed(KeyringUnavailable)
          • if the user chose session-only: child returns snapshot over the pipe,
            parent keeps it in memory only; no persistence
```

`[A]` Every failure path deletes the profile. A stale profile is both a privacy leak and a source of
"wrong account" bugs.

---

## 6. Platform matrix

| Concern | Windows | macOS | Linux |
|---|---|---|---|
| Engine | WebView2 Evergreen | WKWebView | WebKitGTK |
| Presence check | WebView2 runtime version query; if absent, `Failed(WebViewUnavailable)` with install link | always present on supported macOS | `libwebkit2gtk-4.1` package check; `Failed(WebViewUnavailable)` with package hint |
| Profile isolation | per-account user data folder (E31) | `WKWebsiteDataStore` data-store id on macOS 14+; **older macOS shares the default store** (E34 note) | `WebKitWebsiteDataManager` base data directory or ephemeral (E33) |
| Cookie read | `GetCookies` on the cookie manager (E31) | `getAllCookies` (E32) | `get_all_cookies` (E33) |
| HttpOnly visible to host | yes (E31) | yes (E32) | yes (E33) |
| Child process | works | works | works |
| Known trap | WebView2 runtime may be missing on stripped Windows images | data-store identifier requires macOS 14+ | NVIDIA/DMA-BUF rendering issues; reference sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` (E23) |
| Multi-account minimum | any supported Windows | **macOS 14+** for guaranteed isolation; older: serialise + clear default store, or refuse multi-account | WebKitGTK with a base data dir |

`[A]` On macOS < 14 the design either refuses multi-account or runs one login at a time with an
explicit warning. It does not silently share a cookie store between accounts.

---

## 7. Window and navigation policy

The login window is a **browser pointed at TikTok**, not a general browser.

| Policy | Rule | Reason |
|---|---|---|
| Initial URL | one TikTok-controlled entry URL (`/login` candidate, else root) | no attacker-supplied URL |
| Allowed hosts | `www.tiktok.com`, `*.tiktok.com` (assets), plus provider hosts **only** if TikTok itself navigates to them | prevents the window becoming an open browser |
| Everything else | block; offer "open in your browser" on user gesture | least surprise, no phishing surface |
| New windows / popups | deny by default; allow same-site auth popups only if a provider requires them, and never arbitrary | popups are a classic escape hatch |
| Downloads | deny | no file writes from the login surface |
| Permissions | deny camera, microphone, geolocation, notifications, clipboard read | QR is scanned by the phone, not the desktop camera |
| DevTools | disabled in release; enabled only in dev builds | no remote inspection of a live session |
| Remote debugging | never enabled | same |
| Certificate errors | never bypassed; close and report | a MITM warning is a stop, not a click-through |
| Proxy | system proxy only; no custom MITM | no interception |
| Script injection | none; no `evaluate_script` against TikTok's page | avoids tampering and DOM scraping |
| User agent | the platform default | no spoofing games; if TikTok refuses the engine, that is a real limitation |

`[A]` "No script injection" is a deliberate loss of convenience. It means success detection cannot
read the DOM; it uses load events and the cookie store instead (§8).

---

## 8. Landing detection

Three independent signals, combined conservatively:

1. **Navigation event**: top-level URL host is `www.tiktok.com`, and the path is not a login,
   passport, or challenge route. `[A]`
2. **Cookie evidence**: at least one strong identity cookie from the allow-list is present, and no
   deny-listed cookie is captured. `[H]` names (§`TIKTOK_AUTHENTICATION_DEEP_DIVE.md` §3.1).
3. **Post-handoff probe**: a native `GET /foryou` classified by the WAF classifier. `[A]`

Rules:

* Signal 1 alone **never** means success. Signed-out users land on `/foryou` too.
* Signal 2 alone **never** means success. A stale cookie can survive a failed login.
* Signal 3 decides the user-visible state, and is deliberately three-valued:
  `ProbableAuthenticated`, `AnonymousOnly`, `ChallengeRequired`.
* Until an authorized account verifies the signed-in island shape, `ProbableAuthenticated` is shown
  as **"signed in (limited verification)"**. `[A]`

**What is not done:** no DOM query, no injected script, no reading of `document.cookie`, no
detection of a CAPTCHA iframe, no click automation. If TikTok shows a challenge, the user sees it
and handles it. `[A]`

---

## 9. Timeouts and lifecycle

| Timer | Default | Action |
|---|---|---|
| spawn | 10 s | kill, `Failed(SpawnTimeout)` |
| first navigation | 60 s | keep waiting, show "still loading" |
| total login | 10 min | close window, `Cancelled(Timeout)` |
| inactivity | 5 min | warning banner in the main window; no forced close |
| handoff | 15 s | `Failed(HandoffTimeout)`; delete profile |
| probe | 15 s | `Limited` (do not block the UI) |

`[A]` A login window that hangs must never block the main app. The child is a separate process, so
the main UI stays responsive and Cancel is always available.

---

## 10. Account identity and ordering

`[A]` The child does not decide which account it is logging in. The parent reserves an `account_id`
(UUID) **before** spawn and passes it. This prevents a race where two windows claim the same slot.

`[H]` It is not known whether TikTok exposes the signed-in `uniqueId` in a way the native probe can
read. If it does not, the account is labelled from the user's own entry ("Account 1") and from the
probe's best available identity; the app must not guess. If the probe later reveals a different
identity, it shows `AccountMismatch` and asks before overwriting a slot.

---

## 11. What the user sees

1. Settings or account menu: **"Add account"** and **"Sign in to TikTok"**.
2. A consent sheet: sign-in happens in an isolated TikTok window; the app never sees the password;
   the window closes afterwards; the session is stored in the OS keychain; gated features may
   still be limited.
3. The TikTok window opens. A small banner in the main window repeats "finish signing in in the
   TikTok window" and offers Cancel.
4. On success, the window closes, the account chip appears with one of the honest states
   (`signed in`, `limited verification`, `verification needed`, `expired`).
5. Nothing about the main UI changes shape: it is still a native feed, native playback, native
   navigation.

`[A]` There is no password field, no "paste your cookie" box, no code field, no QR rendered by the
native app, and no embedded TikTok view inside the main window. The feature is a **handoff**, not a
browser wrapper.

---

## 12. Failure taxonomy

| Error | Cause | User action |
|---|---|---|
| `WebViewUnavailable` | runtime/package missing | install WebView2 / WebKitGTK |
| `SpawnFailed` | OS refused process | retry; report |
| `Cancelled` | user closed | none |
| `Timeout` | 10 min elapsed | retry |
| `ChildCrash` | nonzero exit, no status | retry; report with class only |
| `NoSessionCookie` | landed but no strong cookie | retry; try another method |
| `KeyringUnavailable` | no Secret Service / locked keychain | unlock, or choose session-only |
| `ProfileInUse` | stale lock | delete profile, retry |
| `ProbeChallenge` | WAF on probe | `ChallengeRequired`; retry only by user action |
| `ProbeExpired` | cookies rejected | re-auth |
| `AccountMismatch` | probe identity ≠ slot | confirm replacement |
| `SessionBleed` | cross-account cookie detected | hard stop; wipe both sessions; report |

Every error carries a **class**, never a page body, cookie value, or URL with query parameters.

---

## 13. Evidence and open items

Evidence: E23 (child-process precedent), E30 (Google embedded block), E31–E34 (cookie/profile
APIs), E27/E28 (terms, retention).

Open: whether `/login` is the right entry; whether WebView2/WKWebView/WebKitGTK complete TikTok's
login without being flagged; whether 2SV appears on every fresh profile; whether a probe can
distinguish authenticated HTML; whether macOS < 14 can isolate at all without ephemeral data
stores. All are tracked in `OPEN_QUESTIONS.md` Q26–Q40 and tested in
`AUTHENTICATION_TEST_PLAN.md`.

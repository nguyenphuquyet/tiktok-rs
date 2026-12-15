# Authentication Security Review

**Status:** design review. No code exists, and no live authentication was performed. This document
threat-models the opt-in authenticated mode before it is built.

**Date:** 2026-12-14. **Companion documents:** `SECURITY_RESEARCH.md` (anonymous client),
`AUTHENTICATION_ARCHITECTURE.md`, `SESSION_MANAGEMENT_DESIGN.md`, `ADR-0015`, `ADR-0016`.

Severity: **Critical** (ship-blocker) · **High** (before any authenticated build) · **Medium**
(before 1.0) · **Low** (track). Status: **Mitigated by design** · **Open** · **Accepted**.

---

## 1. What changes relative to the anonymous client

The anonymous threat model has no account credential (`SECURITY_RESEARCH.md` §1). The authenticated
mode introduces three new asset classes and one new attack surface:

| New asset | Impact if lost |
|---|---|
| Web session cookie set | **full account takeover** until revoked (posting, DMs, settings) |
| Account metadata (labels, avatars, history) | privacy; linkability; social-graph inference |
| Keyring entry integrity | a swapped snapshot could point the client at an attacker's session |

| New surface | Why it is dangerous |
|---|---|
| A browser engine rendering a live, authenticated TikTok page | engine vulnerabilities, navigation escapes, permission prompts |
| A child process holding the cookie store | IPC, lifecycle, crash, and kill-path bugs |
| Multi-account switching | cross-account data bleed is a correctness **and** privacy failure |

`[A]` The security posture therefore changes from "hostile bytes in, no secrets" to "hostile bytes
in, a password-equivalent secret at rest and in memory". That is a categorical increase, not an
increment, and it is why the mode is not the default.

---

## 2. Trust boundaries

```
[untrusted]  TikTok page in the login WebView
                 │  (user types credentials here; app must not see them)
                 ▼
[untrusted]  WebView engine + runtime  ──►  cookie store (host-readable)
                 │
                 ▼
[semi]       login child process  ──►  filtered snapshot
                 │  (length-prefixed status; or keyring-direct)
                 ▼
[trusted?]   OS keyring  ◄── same-user malware can read it
                 │
                 ▼
[semi]       main process memory (jar, snapshot)
                 │
                 ▼
[untrusted]  TikTok HTTP responses  ◄── classified before parsing
```

Two boundaries are easy to get wrong:

1. **Page → child.** A malicious or compromised page can try to navigate the window, open popups,
   request permissions, or exploit the engine. The child must treat the page as hostile while still
   letting the user authenticate.
2. **Child → parent.** If cookie values cross a pipe, they can be captured by process monitoring,
   logged by a wrapper, or leaked in a crash dump. The default path avoids the crossing entirely.

---

## 3. Findings

### A1 — Fake or look-alike login window — **Critical** — Mitigated by design

A native app that renders its own login form is indistinguishable from phishing, and a compromised
build could swap the URL.

**Mitigation:** the app never renders credential fields; the window loads exactly one hard-coded
TikTok URL; the window title and a persistent in-app banner name the isolated TikTok window; the
WebView chrome is the platform's own. No URL is user-supplied. No `--url` flag exists.

**Residual:** a malicious *build* can do anything; code signing and reproducible builds are the
answer, not runtime checks.

### A2 — Session theft at rest — **Critical** — Mitigated by design

A cookie set is a bearer credential.

**Mitigation:** keyring only; no plaintext file; snapshot chunked and committed atomically; profile
directory deleted after handoff; no export; no backup of the keyring item by the app.

**Residual:** same-user malware can read the keyring (`SECURITY_RESEARCH.md` S16). This cannot be
fixed in userland and must be stated, not hidden.

### A3 — Session theft in memory — **High** — Partially mitigated

`SecretString` + zeroize covers the app's own copies. `reqwest::cookie::Jar` stores `String`s and
cannot be zeroized. `wry`/WebView2/WKWebView/WebKitGTK hold their own copies.

**Mitigation:** keep only the active account decrypted; drop and zeroize on switch; no long-lived
snapshots in `app`/`ui`; avoid cloning cookie values.

**Residual:** **accepted** and documented. A process with read access to the app's memory can read
the session.

### A4 — Cookie leakage through logs, errors, crash reports — **Critical** — Mitigated by design

WebView, HTTP, and platform libraries log URLs and headers at trace level.

**Mitigation:**

* `tracing` filter pins `reqwest`, `hyper`, `wry`, `tao`, `webview2` to `warn` in auth builds.
* `SessionCookie` has a redacting `Debug`; no `Display`; no `Serialize` outside the sealed wire type.
* Errors carry classes, never values (`RUST_AUTH_IMPLEMENTATION.md` §2).
* Panic hook prints a fixed message, not the panic payload, in auth builds.
* No crash upload. If ever added, it must be opt-in and scrubbed.
* CI grep: `expose_secret` outside `session` fails; `println!`/`dbg!` in auth crates fails.

**Residual:** OS-level crash dumps (WER, core dumps) may contain memory. Document; consider
disabling dumps per-process where the platform allows.

### A5 — Cross-account bleed — **Critical** — Mitigated by design

One shared jar or client, or one stale response, can show account A's data to account B.

**Mitigation:** per-account jar, client, keyring entry and cache namespace; epoch counter; view-model
reset on switch; login profiles never reused; zero-bleed tests (`SESSION_MANAGEMENT_DESIGN.md` §5).

**Verification:** marker-cookie tests and delayed-response tests are release gates.

### A6 — Attestation capture / replay — **Critical (project integrity)** — Mitigated by design

The easiest way to make authenticated requests "work" is to capture `msToken`, `_abck`, and friends
and replay them. That would cross `ADR-0011`.

**Mitigation:** allow-list capture; deny-list enforced before sealing; CI invariant naming every
deny-listed cookie; policy unit tests; review checklist.

**Residual:** a future contributor can widen the allow-list. The CI test and the ADR amendment
process are the defence.

### A7 — Navigation escape / open browser — **High** — Mitigated by design

A page can link to `file://`, `javascript:`, a phishing domain, or an OS handler.

**Mitigation:** navigation handler allows only `https` + TikTok hosts (plus provider hosts TikTok
itself navigates to); everything else is refused; external links open in the system browser only on
an explicit user gesture; no `file://`, no custom schemes, no `data:`.

### A8 — Popups and new windows — **High** — Mitigated by design

Auth popups are a classic escape hatch and can render arbitrary content outside the allow-list.

**Mitigation:** deny all new windows by default. If a provider requires a popup, allow only its
exact origin and document the exception per provider. Never auto-open.

### A9 — Downloads and file writes — **Medium** — Mitigated by design

**Mitigation:** download handler refuses everything; no file pickers; the child has no reason to
write outside its profile directory.

### A10 — Permission abuse — **Medium** — Mitigated by design

Camera, microphone, geolocation, notifications, clipboard read, MIDI, USB, serial.

**Mitigation:** deny all permission requests. QR login is scanned by the phone; the desktop needs no
camera. Clipboard is never read by the app.

### A11 — DevTools / remote debugging — **High** — Mitigated by design

An open debugging port on a signed-in WebView is a session-exfiltration API.

**Mitigation:** devtools disabled in release; remote debugging never enabled; the feature flag that
enables devtools is not part of release builds; CI asserts the flag is absent from release profiles.

### A12 — TLS interception / certificate bypass — **Critical** — Mitigated by design

**Mitigation:** certificate validation always on; no `danger_accept_invalid_certs`; no custom root;
certificate errors close the window with an explanation; system proxy only, no MITM.

### A13 — Profile left on disk — **High** — Mitigated by design

A WebView profile contains cookies, local storage, IndexedDB, cache, and possibly device-trust state.

**Mitigation:** `ProfileGuard` deletes the directory on success, cancel, timeout, and normal error;
a startup sweep deletes stale `profiles/*` directories; the directory is created with user-only
permissions.

**Residual:** a hard kill (power loss, `SIGKILL`) can leave a profile. The startup sweep handles it;
the next login uses a fresh path regardless.

### A14 — Child process argument injection — **Medium** — Mitigated by design

The parent passes `--account`, `--profile`, `--policy`. A crafted value could escape the profiles
root or inject an argument.

**Mitigation:** `account` is a UUID parsed by type; `profile` is constructed by the parent and
canonicalised under the app-data root; no shell; `Command::arg` only; the child re-validates.

### A15 — IPC tampering / plaintext frame — **High** — Mitigated by design

A local process could write to the child's stdout or read the pipe.

**Mitigation:** default mode sends **no cookie values** over IPC; the child writes the snapshot
directly to the keyring. Session-only mode sends one frame over an anonymous pipe (not a named
pipe), with a length cap and a single read; the parent zeroizes the buffer. A hostile same-user
process can already read memory, so this is defence in depth, not a boundary.

### A16 — Partial writes / orphan chunks — **Medium** — Mitigated by design

**Mitigation:** revisioned chunks, meta-last commit, sha256, `sweep()` on start. A partial snapshot
is never loaded.

### A17 — Session fixation via paste/import — **High** — Mitigated by design

**Mitigation:** no paste/import UI; capture only from the app's own WebView; domain, path, secure,
and expiry validation; reject non-TikTok domains.

### A18 — Page XSS reading non-HttpOnly cookies — **Medium** — Accepted (bounded)

The app cannot prevent TikTok-side XSS. HttpOnly protects the session cookies; non-HttpOnly cookies
(e.g. experiment state) may be readable by page script, which is TikTok's own risk surface.

**Mitigation:** the app does not add script; does not expose a JS bridge; does not store app secrets
in the page.

### A19 — Shoulder surfing / screen capture of the login window — **Medium** — Accepted

The user types a password into a visible window. OS screen capture, remote-desktop software, and
physical observers are outside the app's control.

**Mitigation:** no app screenshots of the login window; no thumbnail capture; warn on first use if
screen sharing is detected? `[U]` not reliably detectable — do not promise it.

### A20 — Clipboard and password managers — **Low** — Accepted

The user may paste a password from a manager into TikTok's page. The app never reads the clipboard.

### A21 — Keylogger / compromised OS — **High** — Out of scope

No userland design defeats a keylogger. State it in the threat model rather than implying
protection.

### A22 — Wrong account in a slot — **High** — Mitigated by design

The parent reserves the slot before spawn; the probe identity is compared with the slot; a mismatch
produces `AccountMismatch` and requires confirmation before overwrite.

### A23 — Stale response paints the wrong account — **High** — Mitigated by design

Epoch counter per account; UI accepts only current-epoch responses; switch bumps the epoch and
clears view models. Tested with delayed responses.

### A24 — Malware replays the stored session — **High** — Accepted (residual)

Same as A2/A3; the only real mitigations are OS keyring, short lifetime, and user revocation.

### A25 — Supply chain of `wry`/`tao`/WebView runtime — **High** — Open

**Mitigation plan:** pinned versions, `cargo deny`/`cargo audit`, `Cargo.lock`, vendored build where
possible, signed installers, WebView2 Evergreen updates. The WebView runtime itself is patched by
the OS/vendor, not by the app.

### A26 — WebView engine vulnerability — **High** — Accepted (inherent)

Rendering a live authenticated page means engine bugs are reachable.

**Mitigation:** keep the runtime current; no devtools; no remote debugging; deny downloads and
permissions; close the engine immediately after handoff. Process isolation bounds the blast radius.

### A27 — Login window used as a general browser — **Medium** — Mitigated by design

**Mitigation:** one URL, allow-list, no address bar, no bookmarks, no tabs, popups denied.

### A28 — Legal/contractual breach — **Critical (distribution)** — Open

Not a security control, but a ship-blocker. The consumer Terms prohibit incorporating the service
into another product and automated access (E27). Legal sign-off is a gate, not a checkbox.

### A29 — 2FA fatigue / account lockout from repeated logins — **Medium** — Mitigated by design

A disposable profile looks like a new device every time, so 2SV may fire repeatedly and repeated
attempts can lock an account.

**Mitigation:** one login at a time; no automatic retry; a visible attempt counter; stop after 3
failed attempts in 24 h; tell the user to use TikTok's own account recovery, not the app.

### A30 — Privacy of account metadata — **Medium** — Mitigated by design

Labels, avatars, and history are personal data.

**Mitigation:** local only; no analytics; avatars stored by content hash; history clearable and
excluded from exports; no cross-account aggregation; no author-level analytics
(`LEGAL_AND_COMPLIANCE.md` §4).

### A31 — Unattended signed-in session on a shared machine — **Medium** — Mitigated by design

**Mitigation:** idle lock for account actions? `[A]` Out of scope for v1; the OS user session is the
security boundary. Provide a visible "sign out" and document it. Optionally require re-auth for
sensitive settings, but there are no sensitive settings.

### A32 — Crash dump captures session memory — **High** — Open

**Mitigation plan:** fixed panic message; no crash upload; document OS dump behaviour; investigate
per-process dump suppression on Windows/macOS/Linux during implementation.

---

## 4. WebView hardening checklist

- [ ] One hard-coded entry URL; no user-supplied URL.
- [ ] Navigation allow-list (`https` + TikTok hosts; provider exceptions documented).
- [ ] New windows denied by default.
- [ ] Downloads denied.
- [ ] All permission requests denied.
- [ ] DevTools off in release; remote debugging off always.
- [ ] Certificate errors are terminal.
- [ ] No script injection, no JS bridge, no `evaluate_script`.
- [ ] No clipboard access.
- [ ] Profile directory user-only, per login, deleted afterwards.
- [ ] Child killed with a job object / process group; orphan sweep on start.
- [ ] WebView runtime version checked and reported.

`[A]` Every unchecked box is a release blocker for the authenticated build, not for the anonymous
default.

---

## 5. Keyring and memory checklist

- [ ] Keyring only; no file fallback.
- [ ] Chunk + meta-last commit; sha256; revision sweep.
- [ ] `SecretString` + zeroize for app-owned copies.
- [ ] Only the active account is decrypted.
- [ ] No secret in `Debug`, `Display`, errors, logs, panics, or tests' snapshot output.
- [ ] Keyring unavailable ⇒ fail closed or session-only by explicit choice.
- [ ] Document that `reqwest::cookie::Jar` retains non-zeroizable copies.

---

## 6. Privacy review

| Question | Answer |
|---|---|
| What personal data is stored? | account label, optional display name/unique id, avatar hash, per-account history/drafts, session cookies |
| Where? | SQLite (non-secret), OS keyring (secret), app cache (media) |
| Why? | to keep the user signed in and to show their own account |
| Retention | until sign-out or cookie expiry; history clearable separately |
| Sharing | none; no analytics, no telemetry, no crash upload |
| Export | metadata export allowed; secrets never exported |
| Deletion | local delete + marker scan; remote revocation is the user's action |
| Children | the product is not directed at children; age gate is a product requirement |

`[A]` A privacy policy is required before any distribution, even a private beta with testers.

---

## 7. Incident response

**Suspected session theft or bleed:**

1. Mark both accounts `Compromised`; stop all requests.
2. Delete keyring entries and profiles; zeroize memory.
3. Tell the user to change their TikTok password and use "log out of all devices".
4. Preserve only non-secret logs (classes, timestamps); never a cookie.
5. File an internal report; do not publish details that help an attacker.

**Engine or library vulnerability:**

1. Disable the authenticated feature flag in the next build.
2. Pin/patch the dependency; re-run the login matrix.
3. The anonymous build is unaffected by design (no engine linked).

**Legal notice:**

1. Stop distribution of the authenticated build.
2. Preserve the research record; do not delete evidence.
3. Take counsel's direction; the anonymous build is a separate decision.

---

## 8. Release gates

| Gate | Condition |
|---|---|
| AG1 | `ADR-0015`/`ADR-0016` accepted by a human |
| AG2 | legal sign-off for the intended distribution model |
| AG3 | authorized test accounts with written consent |
| AG4 | p05 (handoff) and p06 (keyring) prototypes pass |
| AG5 | zero-bleed and cleanup tests pass |
| AG6 | A1–A17, A22, A23 closed or accepted in writing |
| AG7 | WebView hardening checklist complete |
| AG8 | privacy policy + user-facing limitations doc |

No gate may be waived by the engineering team alone. `[A]`

---

## 9. Residual risk statement (for the release notes)

> The authenticated mode stores a TikTok web session in your operating system's keychain. Anyone who
> can read your user account's keychain, memory, or screen can use that session. The app does not
> see your password and does not solve or bypass verification. Signing in may not unlock every
> feature, because TikTok requires additional browser-side proofs that this client deliberately
> does not reproduce.

`[A]` This paragraph is the honest summary. If a build cannot ship with it, the build should not
ship.

# Security Review

> **V1 — superseded by `SECURITY_RESEARCH.md`** (V2), which re-scopes the model for the anonymous,
> HTML-first client. The carried-forward findings are tabulated in that document §4.

**Scope:** the proposed TikTok-RS architecture (no code exists) plus the research prototypes.
**Date:** 2026-12-14. **Method:** threat modelling against the intended data flows, plus review of
the one component already written (p01's loopback listener).

Severity: **Critical** (ship-blocker), **High** (fix before beta), **Medium** (fix before 1.0),
**Low** (track). Status: **Mitigated by design** / **Open** / **Accepted**.

---

## 1. Assets

| Asset | Where it lives | Impact if lost |
|---|---|---|
| Refresh token (180-day) | OS keyring | account takeover until revocation |
| Access token (2 h) | memory | 2 h of API access as the user |
| `client_secret` | **vendor server only** | the whole app's identity; extractable if shipped |
| User's viewing history / resume positions | local SQLite | privacy (behavioural profile) |
| Cached covers | local files | low; signed URLs expire |
| Logs | local files | can leak ids, scopes, `log_id`, paths |
| Update channel | HTTPS manifest + signature | RCE if unsigned |

---

## 2. Trust boundaries

```
[user] ── browser ──► www.tiktok.com        (TikTok controls; we never see the password)
[app]  ── TLS ─────► open.tiktokapis.com    (TikTok; bearer tokens)
[app]  ── TLS ─────► vendor broker          (we control; sees codes/refresh unless wrapped)
[app]  ── localhost► loopback listener       (any local process can connect)
[app]  ── OS ──────► keyring                 (other processes of the same user can, in principle)
[app]  ── disk ────► SQLite + cache          (same-user processes; backups/sync tools)
```

The two boundaries that are easy to get wrong are **localhost** (anything on the machine can hit
the port) and **logs** (the easiest place to leak a token).

---

## 3. Findings

### S1 — `client_secret` in a desktop binary — **Critical** — Mitigated by design

Shipping the secret means every copy of the app shares one credential, extractable in minutes.
The architecture forbids it: `TokenBroker` is the only component that knows the secret and it runs
server-side (`AUTHENTICATION_ARCHITECTURE.md` §4). **Residual risk:** a "temporary" local broker
for development must never reach a release build. Mitigation: `dev-tokens` feature is off in
`release`/`dist` profiles, and CI greps the binary for the secret pattern.

### S2 — Loopback redirect interception — **High** — Mitigated by design (p01)

Any local process can connect to `127.0.0.1:<port>`. p01 shows the mitigations: random `state`,
single-use listener, path check, short lifetime. The intercepted `code` is useless without the
PKCE verifier, which never leaves the process.

**Residual risks:**
* Port scanning can find the listener; the `state` check is the defence, not obscurity.
* If a malicious process wins the race and answers first with a forged `code`, `state` fails and
  the attempt is refused — but the user sees an error. That is correct behaviour.
* **Open (Medium):** p01 compares `state` with `==`, not constant-time. Exploiting a timing
  oracle over loopback to recover a 128-bit random state is impractical, but a constant-time
  compare is free; do it.

### S3 — Token leakage via logs/crash reports — **High** — Mitigated by design

* Tokens are `SecretString`; `Debug` is redacted.
* `tracing` fields are typed; a token cannot be logged without `.expose_secret()`, which is
  denied by a CI grep outside `api/auth`.
* Crash reports: no automatic upload; if ever added, scrub `Authorization` headers and
  `*.token*` fields.
* **Open (Medium):** ensure `reqwest`'s `Debug` for a request (which includes headers at `trace`
  level) is never enabled in release. Set the filter to `info` for `reqwest` explicitly.

### S4 — Keyring availability and fallback — **Medium** — Accepted with policy

Linux without Secret Service would tempt a plaintext fallback. Policy: **refuse to persist** and
require re-login; never write a plaintext refresh token. Documented in
`AUTHENTICATION_ARCHITECTURE.md` §8.

### S5 — Refresh-token rotation race — **High** — Mitigated by design

Two concurrent refreshes: the first rotates the token, the second uses a dead token and logs the
user out permanently. Mitigation: single-flight mutex + generation counter + replace-whole-set
storage. **Open (Low):** a crash between the server's rotation and the local write still loses the
account; the only mitigation is to write immediately and to surface a clear re-auth path.

### S6 — Malicious API/CDN response — **Medium** — Mitigated by design

* `serde` with tolerant defaults, no `deny_unknown_fields`, size caps on bodies (e.g. 8 MiB for
  JSON) to avoid memory exhaustion.
* Images: decode with a pixel/dimension cap before allocating (`image` crate limits), reject
  oversized dimensions, never trust `Content-Length` alone.
* No HTML rendering, no JS, no URL schemes other than `https` for media/covers; `open_external`
  allows only `https` and `mailto`.

### S7 — SQLite injection / corruption — **Medium** — Mitigated by design

* All queries parameterised; no string-built SQL.
* `PRAGMA foreign_keys=ON`; migrations in a transaction with `user_version`.
* A corrupt DB is recoverable: rename to `*.corrupt`, recreate, re-sync. Never "repair" by
  deleting user data silently.

### S8 — Local file playback — **Medium** — Mitigated by design

`PlaybackSource::LocalFile` must accept only user-selected paths, canonicalise them, and never
accept a path from a remote response. `file://` is not a valid media URL from the network layer.

### S9 — Update channel — **High** — Open

Auto-update is a remote-code-execution channel if unsigned. Requirements: signed manifest,
signature verified before applying, TLS pinning optional, rollback protection, and a manual
"check for updates" that shows the version and signature. Not implemented in research; must be
designed before any auto-update ships.

### S10 — Dependency and native-library supply chain — **Medium** — Open

* `cargo deny` (licences, bans, advisories) + `cargo audit` in CI.
* The libmpv binary is a third-party native artefact: pin a hash, build reproducibly, or build
  from source in CI; record provenance in `third_party/`.
* Do not download libmpv at install time.

### S11 — Privacy of local data — **Medium** — Mitigated by design

A viewing history is a behavioural profile. Defaults: history on (needed for resume) but
**local only**, no analytics upload, one-click "clear history", and no author names in logs
(`TIKTOK_NETWORK_RESEARCH.md` §6). ToS III.3(h) forbids building profiles about individuals —
the app must not accumulate data about *other* users, which the API prevents anyway.

### S12 — Impersonation / phishing via the app's own UI — **High** — Mitigated by design

The app must never ask for a TikTok password, never render a fake login form, and must open the
**system browser** for consent. Any in-app credential prompt is a phishing pattern and a
credential-handling liability.

### S13 — Malicious `share_url` / deep links — **Medium** — Mitigated by design

`share_url` and `profile_deep_link` come from TikTok but are still untrusted input. Validate the
host against an allow-list (`www.tiktok.com` and its subdomains), refuse custom schemes, and never
construct a shell command from them.

### S14 — Denial of service against the app itself — **Low** — Accepted

A 20-item page with 4 MB covers can exhaust memory if decoded eagerly. Mitigate: decode covers
at display size, at most N in flight, and cap the decoded pixel budget.

### S15 — Enumeration of the user's content by a local attacker — **Low** — Accepted

The local DB is readable by the same user's processes; OS file permissions are the only control.
Document it; do not pretend to encrypt a local cache without a key the app must also hold.

---

## 4. Secure defaults checklist

- [ ] `#![forbid(unsafe_code)]` in every crate except `media` (FFI) and `platform` (OS).
- [ ] `media` has `#![deny(unsafe_op_in_unsafe_fn)]` and a written safety comment per `unsafe`.
- [ ] No `unwrap`/`expect` outside tests (clippy denied).
- [ ] `panic = "abort"`; no unwinding across FFI.
- [ ] Tokens never in `Debug`/`Display`/logs; CI grep for `expose_secret`.
- [ ] HTTPS only; certificate validation never disabled (no `danger_accept_invalid_certs`).
- [ ] Redirect policy: same-host or allow-listed hosts, max 5 hops.
- [ ] Request/response size caps and timeouts on every client.
- [ ] Loopback listener: 127.0.0.1 only, single-use, state check, 120 s timeout.
- [ ] Keyring only; no plaintext secret fallback.
- [ ] SQLite parameterised; foreign keys on; migrations transactional.
- [ ] `open_external` from a user gesture only; scheme allow-list.
- [ ] Signed updates; no code download at runtime.
- [ ] Logs: ids and counts, not descriptions/handles; rotation + size cap.

---

## 5. Things this review explicitly does **not** protect against

* **A compromised OS or a keylogger.** In-userland, a token is only as safe as the session.
* **TikTok-side compromise.** Out of scope.
* **The user deliberately exporting their data.** Provide it; do not prevent it.
* **A malicious TikTok response that is well-formed.** If TikTok returns a video id pointing at
  the wrong content, the client cannot tell; it will display what it is told.
* **Legal/contractual risk.** That is `LEGAL_AND_COMPLIANCE.md`, not this document.

---

## 6. Review of the research prototypes

| Prototype | Security relevance | Finding |
|---|---|---|
| p01 | implements a real auth callback | found and fixed two robustness bugs (partial read, RST); no credential handling; no network |
| p02 | stores synthetic records | no secrets; temp dir only |
| p03 | CPU only | none |
| p04 | binds a loopback server | test-only; serves synthetic bytes; no auth |

No prototype handles a real token, a real cookie, or real user data. That was a deliberate
constraint of the research phase, and it is why the prototypes can be committed without a
secrets-hygiene review.

---

## 7. Conclusion

The architecture's security posture is dominated by one decision — **never ship
`client_secret`** — and one discipline — **never log or store a token in the clear**. Everything
else is ordinary desktop hygiene: validate inputs, cap sizes, sign updates, and keep the trust
boundaries in one place.

Two items must be closed before a beta: the update-signing design (S9) and the native-library
provenance for libmpv (S10). Two are cheap fixes: constant-time `state` comparison (S2) and a
`reqwest` log-level pin (S3).

# ADR-0016 — Multi-Account Session Storage and Isolation

**Status:** **Proposed** — design only, gated by `ADR-0015` and legal sign-off.
**Date:** 2026-12-14
**Deciders:** architecture research; security review; product owner
**Related:** `ADR-0015` (handoff), `ADR-0014` (anonymous-first), `SESSION_MANAGEMENT_DESIGN.md`,
`RUST_AUTH_IMPLEMENTATION.md`, `AUTHENTICATION_SECURITY_REVIEW.md` (A5, A15, A16, A22, A23)

---

## Context

Section 7 asks for multi-account session handling: several TikTok accounts, switching without a
restart, and no cross-account leakage. `ADR-0015` establishes that a session is a filtered cookie
snapshot in the OS keyring. This ADR decides how more than one of those coexists.

The failure modes are not hypothetical:

* a shared cookie jar sends account A's `Cookie` header on account B's request;
* a shared HTTP client caches a response across accounts;
* a shared WebView profile reuses a login and lands in the wrong account;
* a stale in-flight response paints account A's feed after switching to B;
* a keyring entry is overwritten because two logins used the same slot.

`[F]` TikTok's own web client ships a `multi-account-controller` chunk (E11), which confirms the
feature exists on the web; it says nothing about whether a third-party client is permitted
(E27).

---

## Decision

**Isolate every account completely, keep at most one decrypted session in memory, and make
cross-account bleed a detectable error rather than a silent bug.**

1. **Local account identity.** `AccountId(Uuid)` is generated locally, never TikTok's user id. It
   keys every resource; TikTok's ids are metadata.
2. **Five isolated resources per account:**
   * WebView profile `profiles/<account_id>/` (created per login, deleted after);
   * one `reqwest::cookie::Jar`;
   * one `reqwest::Client` (own connection pool);
   * one keyring namespace `session/<account_id>/*`;
   * one cache/history namespace (`account_id` column + `cache/<account_id>/`).
3. **One active session at a time.** Inactive accounts are ciphertext in the keyring. Switching
   zeroizes the old snapshot and jar, loads the next, and bumps an epoch counter. No app restart.
4. **Epoch fencing.** Every request/response is tagged `(account_id, epoch)`. A response from an
   older epoch is discarded and never paints the UI.
5. **Login serialisation.** One login window at a time. The parent reserves the slot before spawn,
   so two logins cannot claim one account id.
6. **Soft cap: five accounts.** Beyond five, the UI requires removing one.
7. **Anonymous is a slot, not an account.** `AccountId::ANONYMOUS` has its own jar and never
   inherits account cookies; it is not listed in the switcher.
8. **Deletion is ordered and proven.** Delete keyring `meta` first (session becomes invisible),
   then chunks, profile, cache, history, row; then zeroize memory. A marker-cookie disk scan is the
   acceptance test.
9. **Shared immutable assets are allowed.** Public media bytes/covers are content-addressed by hash
   and may be shared, because the hash reveals nothing about the account. The *index* is
   account-scoped.
10. **Platform honesty.** macOS 14+ is required for guaranteed per-account WebView data stores;
    older macOS either refuses multi-account or serialises with an explicit warning. It never
    silently shares a cookie store.

---

## Consequences

**Positive**

* A single, auditable rule ("everything is keyed by account id") prevents most bleed classes.
* Only one decrypted session exists at a time, reducing memory exposure.
* Switching is fast without keeping every account live.
* Deletion and isolation are testable with marker cookies rather than trust.
* Per-account connection pools cost little at a five-account cap.

**Negative**

* More keyring entries and more cache namespaces to manage.
* Per-account clients duplicate TLS sessions and memory.
* Switching requires a keyring read, which may prompt on macOS if the item ACL is strict.
* macOS < 14 multi-account is degraded by platform limitation.
* Background notifications for multiple accounts are not possible; only the active account is live.

**Neutral**

* The account row stores a label, optional profile metadata, state, and timestamps — no secrets.
* The cap is a product choice, not a technical limit.

---

## Alternatives considered

| Alternative | Verdict |
|---|---|
| **One shared jar, account chosen per request** | Rejected: the exact bleed mechanism; one missing header leaks both ways |
| **All sessions decrypted in memory** | Rejected: multiplies exposure for a millisecond-scale gain |
| **Store snapshots in SQLite** | Rejected: plaintext secret store, backups, and easy exfiltration |
| **One persistent WebView profile per account** | Rejected: a second session copy on disk, larger fingerprint, harder deletion |
| **Separate OS user per account** | Rejected: unusable product |
| **No multi-account** | Acceptable fallback; Section 7 asks for it, so it is designed but not required for the anonymous build |

---

## Invariants (CI- and test-enforced)

1. A request for A never carries a cookie from B.
2. A response for epoch *n* is dropped after epoch *n+1*.
3. A login for B never uses A's profile path; A's path is absent before B starts.
4. Sign-out leaves no marker value under the app data root.
5. No SQLite column can hold a cookie value (schema review + grep).
6. The default (anonymous) build has exactly one jar and no account table access.
7. A keyring snapshot is bound to its account id (meta includes it; a swapped blob is rejected).
8. `SessionBleed` is a hard stop that wipes both sessions and requires re-login.

---

## Evidence

* `[F]` TikTok ships a multi-account controller on web: E11.
* `[F]` Session cookies and retention: E14, E28.
* `[F]` Platform data-store isolation APIs: E31, E32, E33, E34.
* `[F]` Reference implementation keeps one profile per login and deletes it: E23.
* `[F]` Consumer Terms are adverse to third-party clients: E27.
* `[F]` Gated routes remain gated regardless of account: E18.

---

## Revisit triggers

* TikTok changes cookie/session semantics in a way that makes per-account jars insufficient.
* A platform removes per-profile data-store isolation.
* A legal opinion narrows what may be stored.
* The account cap proves wrong in usability testing.

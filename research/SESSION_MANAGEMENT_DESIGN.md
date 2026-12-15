# Session Management Design

**Status:** design only; no code. Implements `ADR-0015` (handoff) and `ADR-0016` (multi-account).
The default build holds only an anonymous identity and never executes any of this.

**Scope:** what a session snapshot is, which cookies may enter it, how it is sealed and stored, how
accounts are isolated, how switching and expiry work, and how deletion is proven.

---

## 1. Model

```
Account (SQLite, non-secret)          SessionSnapshot (keyring, secret)
─────────────────────────────         ──────────────────────────────────
account_id : Uuid                     schema_version
label      : String                   policy_version
state      : AuthState                account_id
last_probe : Timestamp                captured_at
created_at : Timestamp                source = WebView
                                      cookies: [SessionCookie]

SessionHandle (memory, active only)
───────────────────────────────────
account_id
jar        : reqwest::cookie::Jar
epoch      : u64          // invalidates stale responses
snapshot   : SessionSnapshot (zeroized on drop)
```

`[A]` Three rules follow from this split:

1. **Secrets never enter SQLite.** The database can be copied, backed up, and inspected; the
   keyring cannot be read without the OS user's authority.
2. **One active session at a time.** Inactive accounts are ciphertext in the keyring, not live jars
   in memory. Switching is a keyring read plus a jar rebuild, measured in milliseconds.
3. **Every request carries an epoch.** A response from a previous epoch is discarded, which is what
   prevents account A's data from painting account B's UI.

---

## 2. Snapshot schema

```rust
pub const SNAPSHOT_SCHEMA: u16 = 1;
pub const POLICY_VERSION: u16 = 1;

pub struct SessionSnapshot {
    pub schema: u16,
    pub policy: u16,
    pub account_id: AccountId,
    pub captured_at: OffsetDateTime,
    pub source: CaptureSource,          // WebView { engine, profile_id }
    pub cookies: Vec<SessionCookie>,    // filtered; never the raw jar
}

pub struct SessionCookie {
    pub name: String,                   // allow-listed, lowercase-compared
    pub value: SecretString,            // Debug redacts
    pub domain: String,                 // ".tiktok.com" or "www.tiktok.com"
    pub path: String,
    pub expires_at: Option<OffsetDateTime>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
}
```

Serialised form (inside the sealed keyring entry):

```json
{
  "schema": 1,
  "policy": 1,
  "account": "b1f0…",
  "captured_at": "2026-12-14T12:00:00Z",
  "source": { "kind": "webview", "engine": "webview2", "profile": "b1f0…" },
  "cookies": [
    { "n": "sessionid", "v": "…", "d": ".tiktok.com", "p": "/", "e": 0, "s": true, "h": true, "ss": "lax" }
  ]
}
```

Short keys keep the blob small; the schema is versioned and never parsed without a version match.

**Size budget `[A]`:** identity cookies are small (tens to low hundreds of bytes each); a filtered
snapshot should be < 8 KiB. A snapshot larger than 16 KiB is rejected as malformed rather than
chunked indefinitely.

---

## 3. Cookie policy

The policy is a **compiled-in allow-list plus deny-list**, versioned, and testable. It is the
mechanism that keeps `ADR-0011` intact while still capturing a session.

### 3.1 Allow-list (capture)

| Group | Names | Capture |
|---|---|---|
| Session identity | `sessionid`, `sessionid_ss`, `sid_tt`, `sid_guard` | yes |
| User identity | `uid_tt`, `uid_tt_ss` | yes |
| CSRF | `tt_csrf_token`, `passport_csrf_token` | yes |
| Device identity | `ttwid`, `tt_chain_token` | yes |
| Routing | `store-idc`, `tt-target-idc` | yes |
| Deferred | `odin_tt`, `sid_ucp_v1`, `ssid_ucp_v1`, `cmpl_token` | only after a test proves need |

### 3.2 Deny-list (never capture)

`msToken`, `_abck`, `bm_sz`, `bm_sv`, `ak_bmsc`, `s_v_web_id`, `sdkid`, and any cookie whose name
or value matches the WAF/attestation patterns in the classifier fixtures.

`[A]` The deny-list is enforced **after** enumeration and **before** sealing, and it is also
asserted by CI against the policy source. A build that can capture a deny-listed cookie fails.

### 3.3 Validation rules

Every cookie must satisfy all of:

1. `domain` is `tiktok.com` or ends with `.tiktok.com`; otherwise drop.
2. `path` starts with `/`; otherwise drop.
3. `secure` is true for every identity cookie; a non-secure identity cookie is dropped and logged
   as a policy violation (name only).
4. `expires_at` is absent or in the future.
5. `value` length ≤ 8 KiB and contains no control characters.
6. Name is on the allow-list and not on the deny-list.
7. Duplicate `(name, domain, path)` triples keep the last one.

`[A]` These rules also defend against **session fixation**: the app never accepts a session from a
user-supplied string, only from its own WebView's store, and only for TikTok's domain.

### 3.4 Policy changes

When `POLICY_VERSION` increases, a snapshot with an older version is:

* still usable for requests in the same run, but
* marked `needs_recapture` and re-captured at the next login; and
* if the new policy forbids a cookie it contains, that cookie is dropped immediately.

`[A]` Dropping is always safer than trusting an old snapshot under new rules.

---

## 4. Sealing and storage

### 4.1 What "sealed" means

"Sealed" = written to the **OS keyring**, which encrypts at rest under the user's login:

| Platform | Backend | Note |
|---|---|---|
| Windows | Credential Manager (DPAPI) | per-user; other users cannot read |
| macOS | Keychain | item ACL; may prompt on access |
| Linux | Secret Service (GNOME Keyring / KWallet) | requires an unlocked session; headless may have none |

`[A]` The design does **not** add application-level encryption on top. A key the app can read, a
same-user attacker can also read; layering AES over a keyring that already encrypts is complexity
without a threat-model gain. The honest statement is: *protected by the OS keyring, readable by
same-user malware* (`SECURITY_RESEARCH.md` S16).

### 4.2 Chunking

`[U]` Keyring backends have undocumented or platform-specific value-size limits; the reference
implementation chunks secrets for this reason (E23). The design uses:

```
service: "tiktok-rs"
user:    "session/<account_id>/meta"      → { revision, chunks, sha256, bytes }
user:    "session/<account_id>/c/<rev>/<i>" → base64 chunk i
```

* chunk size: 1,800 bytes of base64 payload;
* max chunks: 12 (≈ 16 KiB of snapshot after decode);
* `meta` is written **last** and is the commit point;
* a missing or mismatched `sha256` invalidates the whole snapshot.

### 4.3 Atomic replace

```
store(new):
  1. write chunks under a new revision id
  2. write meta pointing at the new revision        ← commit
  3. delete chunks of the previous revision (best effort)

delete():
  1. delete meta first                              ← entry disappears atomically
  2. delete chunks (best effort; orphans are swept on next start)
```

`[A]` A crash between 1 and 2 leaves orphan chunks but no visible session; a sweep removes them.
A crash after 2 leaves a valid session. There is no state in which a half-written snapshot is
loaded.

### 4.4 Keyring unavailable

| Situation | Behaviour |
|---|---|
| Default authenticated mode | **fail closed**: `KeyringUnavailable`; do not persist |
| User chose "session only" | keep the snapshot in memory for this run; re-login next launch |
| Linux headless | detect no Secret Service and offer session-only |
| Keychain locked | prompt the OS; if the user declines, `KeyringUnavailable` |

`[A]` Never write a plaintext fallback file. A session that dies at exit is better than a cookie
jar on disk.

---

## 5. Per-account isolation

Every account owns **five** independent things:

| Resource | Isolation |
|---|---|
| WebView profile | `profiles/<account_id>/`, deleted after handoff |
| Cookie jar | one `reqwest::cookie::Jar` per `SessionHandle` |
| HTTP client | one `reqwest::Client` per account (own pool, own jar) |
| Keyring entry | `session/<account_id>/*` |
| Cache / history namespace | `account_id` column + `cache/<account_id>/` |

Soft cap: **5 accounts**. More accounts multiply keyring entries and memory; the product has no
feature that needs more.

`[A]` A shared `Client` with a shared jar is forbidden even if it looks simpler: it is the exact
mechanism by which one account's `Cookie` header leaks into another account's request.

### 5.1 Request path

```
FeedService::load(account_id)
  → SessionRegistry.active() must equal account_id, else Cancelled(StaleEpoch)
  → Client(account) GET url
      header Cookie: built by that account's jar only
  → response tagged with epoch
  → UI accepts only if epoch == current
```

No global `Cookie` header is ever assembled by hand. The jar is the only source.

### 5.2 Shared immutable assets

`[A]` Public media bytes and covers may be stored **content-addressed by hash** and shared across
accounts, because the bytes are public and the hash reveals nothing about who fetched them. The
**index** (who watched what, resume position, drafts) is per-account. This keeps the cache efficient
without linking accounts.

### 5.3 Switching

1. User selects account B.
2. Cancel in-flight work for A: bump A's epoch; drop A's client (connection pool closes lazily).
3. Zeroize A's snapshot and jar.
4. Load B's snapshot from the keyring; rebuild B's jar and client.
5. Bump B's epoch; clear account-scoped view models; load B's cached feed.
6. Probe B if `last_probe` is older than the policy window.

`[A]` No app restart. The switch is a keyring read plus jar rebuild; the UI shows cached data
immediately and refreshes.

### 5.4 Zero-bleed invariants

1. A request for account A never carries a cookie from B. Tested with marker cookies in two jars.
2. A response for epoch *n* never paints the UI after epoch *n+1*. Tested with an artificially
   delayed response.
3. The login WebView for B never reuses A's profile directory. Tested by asserting distinct paths
   and by deleting A's directory before B's login.
4. Deleting account A leaves no A cookie value anywhere under the app data root. Tested with a
   disk scan for a marker.
5. Anonymous mode is its own jar and never inherits an account's cookies.

---

## 6. Expiry and probing

`[F]` `sid_tt` is retained 2 months and `ttwid` 1 year (E28); `tt_chain_token` 6 months (E14).
`[U]` Server-side idle timeout and rotation are unknown.

| Trigger | Action |
|---|---|
| app start, account active | probe if `last_probe` > 24 h |
| any request returns a login redirect | mark `Expired`; prompt re-auth |
| probe returns HTML with a user identity | `ProbableAuthenticated`; update `last_probe` |
| probe returns anonymous context | `Limited`; do not claim signed in |
| probe returns WAF stub | `ChallengeRequired`; no retry loop |
| 7 days without a successful probe | downgrade to `Limited` and show a re-auth hint |

`[A]` There is **no refresh operation**. Cookies are not refresh tokens; the only renewal is a new
user-driven login. Any "silent refresh" would be an invented auth flow.

---

## 7. Sign-out and deletion

### 7.1 Local sign-out (guaranteed)

Order matters:

1. Mark the account `SigningOut`; cancel in-flight work; bump epoch.
2. Delete the keyring `meta` entry (session becomes invisible).
3. Delete keyring chunks.
4. Delete the per-account WebView profile if any survived.
5. Delete the per-account cache namespace and history rows.
6. Delete the account row (or keep a label with no secret, user's choice).
7. Zeroize the in-memory snapshot and jar.

Failure at any step is reported; the session is already invisible after step 2.

### 7.2 Remote sign-out (best effort, not guaranteed)

`[U]` No verified logout endpoint. The app does **not** re-inject cookies into a WebView to click
"Log out". Instead:

* it tells the user the local session is gone;
* it links to TikTok's "log out of all devices" settings so the user can revoke server-side;
* it records that remote revocation is the user's action, not the app's.

`[A]` This is less convenient and more honest than pretending a local delete revokes a server
session.

### 7.3 Cleanup proof

The test plan requires a **marker-cookie scan**: after sign-out, search the app data root for the
unique marker value; zero hits. This is the only credible evidence that "delete" means delete.

---

## 8. Data model (SQLite, non-secret)

```sql
CREATE TABLE accounts (
  account_id      TEXT PRIMARY KEY,      -- UUID, not a TikTok id
  label           TEXT NOT NULL,
  platform_user   TEXT,                  -- nullable; only if probe reveals it
  unique_id       TEXT,                  -- nullable; display only
  display_name    TEXT,
  avatar_hash     TEXT,                  -- content hash, not a URL
  state           TEXT NOT NULL,         -- enum as text
  last_probe_at   INTEGER,               -- unix seconds
  created_at      INTEGER NOT NULL,
  keyring_ref     TEXT NOT NULL          -- "session/<uuid>", no secret
);

CREATE TABLE account_cache_index (
  account_id  TEXT NOT NULL REFERENCES accounts(account_id) ON DELETE CASCADE,
  kind        TEXT NOT NULL,
  key         TEXT NOT NULL,
  value_hash  TEXT,
  expires_at  INTEGER,
  PRIMARY KEY (account_id, kind, key)
);
```

`[A]` No cookie, token, header, or URL-with-query is stored here. Avatars are content hashes so a
database dump does not reveal a profile URL.

---

## 9. Memory hygiene

| Measure | Status |
|---|---|
| Cookie values wrapped in `SecretString`; `Debug` redacts | design |
| Snapshot zeroized on drop/switch/sign-out | design |
| No `Display` for secrets; no `serde` derive on types that could be logged | design |
| `reqwest::cookie::Jar` stores `String`s and cannot be zeroized | **residual risk** — documented |
| No secrets in error types, logs, panics, or crash reports | design + CI grep |
| Panic hook scrubs? | **not possible reliably**; rely on no-secret-in-message policy |

`[A]` Claiming "zeroized memory" while a third-party jar holds copies would be false. The design
says what it does and names the residue.

---

## 10. Threat notes specific to sessions

| Threat | Mitigation |
|---|---|
| Cookie theft from disk | keyring only; no plaintext; profile deleted |
| Cookie theft from logs | no values logged; redaction tests |
| Session fixation (user-pasted cookie) | no paste UI; capture only from the app's WebView |
| Cross-account bleed | per-account jar/client/cache; epoch checks; tests |
| Stale response paints wrong account | epoch counter, cleared view models |
| Replay of attestation | deny-list; policy test; CI invariant |
| Over-broad capture | allow-list; deferred OAuth tokens |
| Profile left on disk | delete after handoff, on cancel, and on crash recovery |
| Keyring locked/unavailable | fail closed; session-only by explicit choice |
| Malicious site in login window | host allow-list; popups denied; no downloads |
| MITM | TLS verification always on; no certificate bypass |

Full threat model: `AUTHENTICATION_SECURITY_REVIEW.md`.

---

## 11. Acceptance criteria

1. Two accounts with distinct marker cookies never see each other's `Cookie` header.
2. A denied cookie name cannot enter a snapshot (unit test on the policy).
3. A snapshot round-trips through the keyring and rebuilds a working jar.
4. Keyring failure produces `KeyringUnavailable`, never a plaintext file.
5. Sign-out leaves zero marker hits on disk.
6. Switching accounts cancels in-flight requests and discards stale responses.
7. The login profile directory is absent after success, cancel, timeout, and crash.
8. No secret appears in `Debug`, logs, or error messages (grep + unit tests).

These are test-plan rows, not aspirations (`AUTHENTICATION_TEST_PLAN.md` §5).

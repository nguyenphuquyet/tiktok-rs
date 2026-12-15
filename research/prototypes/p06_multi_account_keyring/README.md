# p06 — Multi-Account Keyring Store (planned)

**Status:** **NOT EXECUTED.** Designed, not built. No TikTok account required.

**Question it answers:** can two account snapshots be stored in the OS keyring with chunking,
atomic replace, revisioned deletion, account binding, and a provable no-plaintext result — and can
two cookie jars be proven not to bleed?

**Decision it informs:** `ADR-0016`, `SESSION_MANAGEMENT_DESIGN.md` §4–§7,
`AUTHENTICATION_TEST_PLAN.md` M14–M24.

---

## Method (planned)

1. **Synthetic snapshots.** Two `SessionSnapshot`s, A and B, each with:
   * 8–12 identity cookies including a unique `probe_marker` value;
   * a blob size chosen to force 2–3 keyring chunks.
2. **Store**: `KeyringSessionStore::store` for A and B under distinct account ids.
3. **Load**: read both back; assert byte-identical after decode, correct account binding, correct
   cookie count.
4. **Atomic replace**: overwrite A with A′ (different marker), assert A′ is visible and no chunk of
   the old revision is referenced.
5. **Delete**: delete A; assert `load(A) == None`, marker scan of the keyring service finds no A
   value, and B is untouched.
6. **Crash simulation**: write chunks for C but not `meta`; assert `load(C) == None` and `sweep()`
   removes the orphan chunks.
7. **Unavailable keyring**: a fake backend returns `KeyringUnavailable`; assert no file is created
   anywhere under the app data root.
8. **Zero-bleed jars**: build two `reqwest::cookie::Jar`s from A and B; issue local requests to a
   loopback server that records the `Cookie` header; assert each header contains only its own
   marker.

---

## Planned acceptance criteria

| # | Check | Pass |
|---|---|---|
| P6-1 | A and B round-trip | values equal, only in memory during the assertion |
| P6-2 | A > 1 chunk | reassembles; sha256 matches |
| P6-3 | Replace is atomic | new revision visible; old unreferenced |
| P6-4 | Delete removes visibility first | `load` returns `None` immediately |
| P6-5 | Delete removes chunks | no A marker in the service |
| P6-6 | B unaffected by A's delete | B loads |
| P6-7 | Orphan chunks swept | chunk count returns to baseline |
| P6-8 | Account binding | swapping A's blob into B's key is rejected |
| P6-9 | No plaintext | disk scan finds no marker |
| P6-10 | Keyring unavailable | typed error; no file |
| P6-11 | Header isolation | A's request has no B marker and vice versa |
| P6-12 | Trace log clean | `RUST_LOG=trace` output contains no marker |

---

## Platform matrix

| Platform | Backend | Expected | Note |
|---|---|---|---|
| Windows 11 | Credential Manager | pass | per-user DPAPI |
| macOS 15 | Keychain | pass | may prompt on first access |
| macOS 13 | Keychain | pass | same |
| Ubuntu 24.04 (desktop) | Secret Service | pass | session must be unlocked |
| Ubuntu 24.04 (headless) | none | fail closed | asserts P6-10 |

`[U]` The exact per-entry size limits of each backend are undocumented. P6-2 exists to find the
practical limit; the 1,800-byte chunk constant is provisional.

---

## What it does not test

* Real TikTok cookies or session validity.
* WebView profile isolation (p05).
* UI account switching (app-level tests).
* Remote revocation (unavailable without an account).

## Limitations

* Keyring access may prompt; CI runs the fake backend only.
* A marker scan can prove absence in the app data root and the keyring service, but cannot prove
  absence from OS crash dumps or swap. That is stated, not papered over.
* Chunk-size results on one OS do not transfer to another; run per platform.

## Exit

If P6-2 or P6-8 fails, `ADR-0016` is amended before implementation. If the keyring cannot store a
realistic snapshot on any platform, the authenticated mode falls back to session-only (no
persistence) rather than plaintext.

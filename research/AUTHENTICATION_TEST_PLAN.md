# Authentication Test Plan

**Status:** **not executed.** No authorized TikTok account exists for this research, and no login
was attempted. Every TikTok-dependent row below is marked `NOT EXECUTED`; the mechanism rows are
`PLANNED` and can be run without TikTok.

**Purpose:** define the evidence that must exist before the authenticated mode is considered
implementable, and the evidence that must exist before it is distributed.

---

## 1. Rules of the test campaign

1. **Authorized accounts only.** Testers use accounts they own, created for testing, with written
   consent. No real user's account, session, or data.
2. **No bypass.** No CAPTCHA solving, WAF emulation, signing, clearance replay, header mutation,
   IP rotation, or rate-limit evasion. A challenged request is recorded and the test stops.
3. **No credential capture by the harness.** The test harness never records a password, code, or
   cookie value. Screenshots of the login window are not captured.
4. **One login at a time.** No parallel login windows, no retry storms; at most 3 attempts per
   account per 24 h.
5. **Fixtures, not live data, for CI.** CI uses the local test page and saved fixtures; live tests
   are manual and tagged.
6. **Evidence minimisation.** Evidence is: state transitions, timings, cookie **names** and counts,
   HTTP classes, and pass/fail. Never values.
7. **Stop conditions.** A challenge that cannot be completed by a human, an unexplained logout, a
   suspected bleed, or a legal concern ends the campaign and triggers review.

---

## 2. Environments

| Env | Platform | Engine | Purpose |
|---|---|---|---|
| T1 | Windows 11 24H2 | WebView2 Evergreen | primary desktop target |
| T2 | Windows 10 22H2 | WebView2 Evergreen | older runtime, missing-runtime path |
| T3 | macOS 15 | WKWebView | modern data-store isolation |
| T4 | macOS 13 | WKWebView | **shared default data store** limitation |
| T5 | Ubuntu 24.04 | WebKitGTK 4.1 | Linux primary |
| T6 | Ubuntu 24.04 headless | none | keyring-unavailable path |
| T7 | CI (Linux) | none | unit/integration with fakes |
| T8 | local test server | none | handoff mechanism, no TikTok |

`[A]` T4 is included specifically to prove the documented multi-account limitation rather than
discover it in the field.

---

## 3. Test data

| Item | Value |
|---|---|
| Account A | authorized test account, password + 2SV enabled |
| Account B | second authorized test account, distinct marker |
| Marker cookie | synthetic cookie set by the local test page, unique per run |
| Local page | `https://127.0.0.1:<port>/login` with a self-signed cert trusted only for the test |
| WAF stub | saved 1,462-byte fixture (E01) |
| Probe fixtures | authenticated-like HTML, anonymous HTML, challenge stub, login redirect |

`[A]` The local page is the only way to test HttpOnly capture, profile isolation, and deletion
without an account.

---

## 4. Mechanism tests (no TikTok account required) — **PLANNED**

| # | Case | Steps | Pass |
|---|---|---|---|
| M1 | HttpOnly capture | local page sets `HttpOnly; Secure` cookie; child reads store | cookie present in filtered snapshot; page JS cannot read it |
| M2 | Deny-list | local page sets `msToken`, `_abck`, `s_v_web_id` | policy drops all three; snapshot has none |
| M3 | Allow-list | local page sets `sessionid`, `sid_tt`, `ttwid` | all captured |
| M4 | Domain guard | local page sets a cookie for `.example.com` | dropped |
| M5 | Non-secure identity | sets `sessionid` without `Secure` | dropped + policy violation recorded |
| M6 | Expired cookie | sets an expired identity cookie | dropped |
| M7 | Oversize value | sets a 9 KiB cookie | dropped |
| M8 | Profile isolation | two runs, two profiles, distinct markers | run B cannot see A's marker |
| M9 | Profile deletion (success) | complete a synthetic login | profile directory absent |
| M10 | Profile deletion (cancel) | close the window | directory absent; no keyring write |
| M11 | Profile deletion (crash) | kill the child | next start sweeps the directory |
| M12 | Child status mapping | stub child emits each code | parent state matches the table |
| M13 | IPC cap | stub child emits an oversized frame | parent rejects, no allocation blow-up |
| M14 | Keyring round-trip | store/load/delete a snapshot | byte-identical after load; absent after delete |
| M15 | Keyring chunking | snapshot > 1 chunk | reassembles; sha256 matches |
| M16 | Partial write | kill between chunks and meta | `load` returns absent/corrupt, not partial |
| M17 | Orphan sweep | write unreferenced chunks | `sweep` removes them |
| M18 | Keyring unavailable | fake store returns error | `KeyringUnavailable`; no file created |
| M19 | No plaintext | scan app data root for marker | zero hits |
| M20 | No logs | run with `RUST_LOG=trace` | no cookie value in output |
| M21 | Redacted Debug | format snapshot/session at `{:?}` | values absent |
| M22 | Zero-bleed headers | two clients, marker cookies | each request carries only its own marker |
| M23 | Stale response | delay A's response, switch to B | A's response is discarded |
| M24 | State machine | enumerate transitions | no illegal transition accepted |
| M25 | UI has no credential widget | grep + widget test | zero text inputs in the auth UI module |
| M26 | Default build has no engine | `cargo tree --no-default-features` | no `wry`/`tao` |

---

## 5. TikTok login tests (authorized accounts) — **NOT EXECUTED**

### 5.1 Entry and rendering

| # | Case | Pass |
|---|---|---|
| L1 | Login window opens on Windows | window shows TikTok's page; no certificate error |
| L2 | Same on macOS | same |
| L3 | Same on Linux | same; no DMA-BUF crash |
| L4 | Login page is TikTok's | host and page chrome correct; app shows no credential field |
| L5 | Consent sheet shown | text matches the approved copy; declining does nothing |
| L6 | Missing WebView2 runtime (T2 simulated) | `WebViewUnavailable` with install link; no crash |

### 5.2 Methods

| # | Case | Pass | Notes |
|---|---|---|---|
| L7 | Username + password | landing + strong cookie + probe | primary path |
| L8 | E-mail + password | same | region-dependent |
| L9 | Phone + password | same | region-dependent |
| L10 | Phone + one-time code | same | code entered in TikTok page only |
| L11 | QR scan with signed-in phone | same | phone performs auth |
| L12 | Passkey | recorded outcome | may be unavailable on desktop |
| L13 | Google button | recorded outcome | expected blocked (`disallowed_useragent`) |
| L14 | Apple button | recorded outcome | provider-dependent |
| L15 | Facebook / LINE / Kakao | recorded outcome | provider-dependent |
| L16 | Wrong password | error shown by TikTok; app stays `AwaitingUser` | no app-side retry |
| L17 | Cancel mid-login | `Cancelled`; no keyring entry; profile gone | |
| L18 | Total timeout | `Timeout` at 10 min | |
| L19 | Window closed by OS | child exits; parent cleans up | |

### 5.3 Verification

| # | Case | Pass |
|---|---|---|
| L20 | SMS 2SV | user completes in window; landing follows |
| L21 | E-mail 2SV | same |
| L22 | Authenticator 2SV | same |
| L23 | 2SV on a fresh profile | recorded: does it fire every login? |
| L24 | CAPTCHA shown | user completes; app does not interact |
| L25 | CAPTCHA abandoned | `ChallengeUnresolved`; no retry loop |
| L26 | Age/region gate | user completes; recorded |
| L27 | Challenge on the native probe | `ChallengeRequired`, not `Expired` |

### 5.4 Session use

| # | Case | Pass |
|---|---|---|
| L28 | Probe after login | state is `Authenticated` or `Limited` with the correct label |
| L29 | Native `/foryou` with session | HTML, not challenge; record whether personalisation differs |
| L30 | Comments read | still works; record any difference |
| L31 | Gated route with session | record class; **expected still gated** (attestation) |
| L32 | Restart app | session loads; probe passes; no re-login |
| L33 | Cookie expiry (simulated by deleting a cookie) | `Expired`; re-auth prompt |
| L34 | Password change elsewhere | next probe `Expired`; re-auth |
| L35 | Remote "log out all devices" | next probe `Expired` |
| L36 | Network loss during handoff | typed failure; no partial snapshot |
| L37 | Clock skew +24 h | no false `Expired`; probe decides |

### 5.5 Multi-account

| # | Case | Pass |
|---|---|---|
| L38 | Add account B after A | both listed; A stays valid |
| L39 | Switch A→B→A | no restart; correct data each time |
| L40 | Zero-bleed with real sessions | no A cookie in B's request (header capture by a local proxy? **no** — use app-level assertion) |
| L41 | Concurrent switch during fetch | stale response discarded |
| L42 | Remove A | A's keyring, cache, profile gone; B unaffected |
| L43 | Login B while A active | serialised; A's client untouched |
| L44 | macOS 13 two accounts | refused or explicitly warned (shared store) |

`[A]` L40 must not be implemented by intercepting TLS. It is asserted inside the HTTP layer by
comparing the jar used for the request with the account id, plus a marker-cookie unit test.

### 5.6 Sign-out and cleanup

| # | Case | Pass |
|---|---|---|
| L45 | Local sign-out | keyring, cache, profile, history gone; marker scan zero |
| L46 | Sign-out with in-flight request | request cancelled; no UI update |
| L47 | Remote revocation guidance | link to TikTok settings present; app does not claim remote logout |
| L48 | Uninstall behaviour | app data root removable without leftovers |

---

## 6. Security tests

| # | Case | Pass |
|---|---|---|
| S1 | Navigation to `https://example.com` in the login window | blocked |
| S2 | `file://` navigation | blocked |
| S3 | `javascript:` URL | blocked |
| S4 | Popup attempt | denied |
| S5 | Download attempt | denied |
| S6 | Camera/mic/geo request | denied |
| S7 | DevTools in release | unavailable |
| S8 | Invalid certificate | terminal error |
| S9 | `RUST_LOG=trace` | no secret |
| S10 | Panic during handoff | fixed message; no secret |
| S11 | Crafted `--profile` path | rejected |
| S12 | Crafted account id | rejected |
| S13 | Oversized IPC frame | rejected |
| S14 | Deny-listed cookie injected by page | dropped |
| S15 | Snapshot with swapped account id | rejected by meta/sha binding |

`[A]` S15 requires binding the account id into the authenticated chunk hash (or the meta HMAC).
Without it, a keyring writer could swap one account's blob for another. The design must add that
binding; it is recorded here as an open implementation requirement.

---

## 7. Platform matrix summary

| Case | Win 11 | Win 10 | macOS 15 | macOS 13 | Ubuntu 24 | Headless |
|---|---|---|---|---|---|---|
| L1–L3 window | ☐ | ☐ | ☐ | ☐ | ☐ | n/a |
| L7 password | ☐ | ☐ | ☐ | ☐ | ☐ | n/a |
| L11 QR | ☐ | ☐ | ☐ | ☐ | ☐ | n/a |
| L28 probe | ☐ | ☐ | ☐ | ☐ | ☐ | n/a |
| L38 multi-account | ☐ | ☐ | ☐ | ☐ (refuse) | ☐ | n/a |
| M14 keyring | ☐ | ☐ | ☐ | ☐ | ☐ | ☐ (fail closed) |

---

## 8. Acceptance gates

| Gate | Evidence required |
|---|---|
| AT1 | All M rows pass in CI (fixtures/fakes) |
| AT2 | p05 mechanism demo on Windows, macOS, Linux |
| AT3 | p06 keyring demo: chunk, round-trip, delete, marker scan |
| AT4 | L7 + L11 + L20–L25 pass on at least one authorized account per platform |
| AT5 | L28–L37 pass; session survives restart and fails honestly on revocation |
| AT6 | L38–L44 pass; zero-bleed and cleanup proven |
| AT7 | S1–S15 pass |
| AT8 | `AUTHENTICATION_SECURITY_REVIEW.md` gates AG1–AG8 closed |
| AT9 | Legal sign-off recorded |

**No distribution** before AT8 + AT9. **No implementation merge** before AT1–AT3.

---

## 9. Evidence format

Each run produces a short record:

```text
case:        L7
env:         T1 Windows 11 24H2 / WebView2 1xx.x
date:        2026-xx-xx
result:      pass | fail | blocked
states:      AuthPending → AwaitingUser → Handoff → Probing → Authenticated
timings:     spawn 1.2 s, first paint 2.8 s, handoff 0.3 s, probe 0.9 s
cookies:     9 captured, 0 denied, names only
notes:       no values recorded
```

`[A]` A test that cannot be written in this format is probably recording something it should not.

---

## 10. What this plan cannot prove

* That TikTok permits the behaviour (legal, not testable).
* That the session will not be revoked by a future server-side change.
* That a third-party provider will continue to allow its flow in a WebView.
* That the engine has no exploitable bug.
* That the user's OS is uncompromised.

These are stated in the report and the release notes rather than converted into false confidence.

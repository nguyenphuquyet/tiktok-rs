# p05 — Isolated WebView Cookie Handoff (planned)

**Status:** **NOT EXECUTED.** This prototype is designed but not built. It requires no TikTok
account and no network egress; it is the first implementation step after `ADR-0015` is accepted.

**Question it answers:** can a child process open a platform WebView against a **local** page, read
HttpOnly cookies through the host API, apply an allow/deny policy, hand the result to a parent
without leaking it, and delete the profile completely?

**Decision it informs:** `ADR-0015`, `LOGIN_FLOW_ARCHITECTURE.md` §2–§3,
`SESSION_MANAGEMENT_DESIGN.md` §3–§4, `AUTHENTICATION_TEST_PLAN.md` M1–M13.

---

## Why a local page

A real TikTok login is not available (no authorized account), and using one would not answer the
mechanism question any better. A local HTTPS page lets the test:

* set cookies with every attribute that matters (`HttpOnly`, `Secure`, `SameSite`, domain, expiry,
  size);
* prove that page JavaScript cannot read an HttpOnly cookie while the host can;
* prove profile isolation with two runs and distinct marker values;
* run offline and deterministically in CI.

The local page is **not** a mock of TikTok's auth. It is a test of the host's cookie API and
process lifecycle.

---

## Method (planned)

1. **Child** (`p05_handoff --profile <dir> --url https://127.0.0.1:<port>/login`):
   * builds a `tao` window + `wry` WebView with the given profile;
   * navigates only to the local origin;
   * after `PageLoadEvent::Finished`, calls the platform cookie API (`cookies()`);
   * prints cookie **names and attributes only**, never values;
   * exits with a status code.
2. **Local server**: serves `/login`, which sets:
   * `sid_tt` (HttpOnly, Secure, SameSite=Lax) — allow;
   * `ttwid` (HttpOnly, Secure) — allow;
   * `msToken` (HttpOnly) — deny;
   * `_abck` — deny;
   * `probe_marker` = a per-run UUID (non-HttpOnly) — isolation marker;
   * `oversize` (9 KiB) — reject;
   * `expired_sid` (expired) — reject;
   * `baddomain` for `.example.com` (set via a second host mapping) — reject.
3. **Parent**:
   * spawns the child with a reserved profile path;
   * reads a length-prefixed status frame;
   * asserts the policy result;
   * deletes the profile and scans for the marker value.
4. **Variants**: success, cancel (close window after 1 s), kill (SIGKILL/ TerminateProcess), and
   "no strong cookie" (page sets only `probe_marker`).

---

## Planned acceptance criteria

| # | Check | Pass |
|---|---|---|
| P5-1 | Host reads `sid_tt`/`ttwid` | present in the host's enumeration |
| P5-2 | Page JS cannot read `sid_tt` | `document.cookie` does not contain it |
| P5-3 | Policy rejects `msToken`, `_abck` | absent from the filtered set |
| P5-4 | Policy rejects oversize/expired/bad-domain | absent |
| P5-5 | Two profiles do not share `probe_marker` | each run sees only its own |
| P5-6 | Profile deleted on success | directory absent |
| P5-7 | Profile deleted on cancel | directory absent |
| P5-8 | Profile deleted after kill (next start sweep) | absent after sweep |
| P5-9 | No cookie value on stdout | grep finds no marker value |
| P5-10 | Status codes map correctly | five variants map to five outcomes |

---

## Planned platform matrix

| Platform | Engine | Expected result | Known trap |
|---|---|---|---|
| Windows 11 | WebView2 | pass | runtime must be installed |
| macOS 15 | WKWebView | pass | data-store identifier |
| macOS 13 | WKWebView | pass for one profile; isolation degraded | shared default store |
| Ubuntu 24.04 | WebKitGTK 4.1 | pass | DMA-BUF on NVIDIA |

A platform that fails P5-1 or P5-5 blocks the authenticated mode on that platform; the anonymous
build is unaffected.

---

## What it does not test

* TikTok's login page, methods, 2SV, CAPTCHA, or QR.
* Session acceptance by TikTok.
* Keyring storage (that is p06).
* Multi-account switching (that is p06 + the app tests).

## Limitations

* The local page is trusted; a real page is hostile. Navigation and permission policy need the
  separate S-series tests.
* Self-signed certificates require a test-only trust store; this must never leak into the product.
* Timing on a local origin says nothing about TikTok's first paint.

## Exit

Build only after `ADR-0015` gate G1–G3. If P5-1/P5-5 fail on a platform, record it and disable the
mode there rather than weaken isolation.

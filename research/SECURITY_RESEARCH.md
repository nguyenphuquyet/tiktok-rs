# Security Research (V2)

**Scope:** the V2 architecture (`RUST_CLIENT_ARCHITECTURE.md`) and the anonymous, HTML-first data
plane (`ADR-0012`). No production code exists. This supersedes `SECURITY_REVIEW.md` (V1), which
was written for an OAuth/Developer-API product; the V1 findings that still apply are carried
forward with new ids.

**Date:** 2026-12-14. **Method:** threat modelling against observed data flows, plus source review
of the reference implementation for transferable hygiene lessons. No live exploit was attempted
against TikTok, and no security control was probed.

Severity: **Critical** (ship-blocker) · **High** (before beta) · **Medium** (before 1.0) ·
**Low** (track). Status: **Mitigated by design** · **Open** · **Accepted**.

---

## 1. Assets

| Asset | Where it lives | Impact if lost |
|---|---|---|
| `ttwid` (anonymous device id) | memory; optional local file | low: linkability, not account access |
| `tt_csrf_token` / `tt_chain_token` | memory only | low: session-adjacent, not a credential |
| Signed media URLs | item JSON, logs risk | **medium–high**: bearer-like access until expiry (~2 days) |
| Cached media / covers | local files | copyright exposure; privacy of what was watched |
| Viewing history / resume positions | local SQLite | **privacy**: behavioural profile |
| Parsed comments and profiles | local SQLite | privacy of third parties; never aggregate |
| Logs | local files | can leak URLs, ids, paths |
| Update channel | HTTPS manifest | **RCE** if unsigned |
| Decoder native code | process | memory-safety bugs in C |
| Session snapshot (opt-in auth build only) | OS keyring | **account takeover** |
| Account metadata (labels, avatar hashes, history) | SQLite / cache | privacy, linkability |

**Note:** the **default** build has **no** TikTok account credential. That removes the largest asset
class and is the main security benefit of `ADR-0014`. The **opt-in** authenticated build
(`ADR-0015`, non-default) adds a password-equivalent session snapshot; its threats are in §3A and
`AUTHENTICATION_SECURITY_REVIEW.md`, and they are categorically larger.

---

## 2. Trust boundaries

```
[untrusted] TikTok edge HTML/JSON ──► parser ──► domain types
[untrusted] TikTok CDN bytes      ──► container parser ──► H.264 decoder ──► frames
[untrusted] comment text / captions / metadata ──► UI (text only, never HTML)
[semi]      local disk (same user) ──► SQLite / cache
[semi]      local processes ──► no listening socket in v1
[untrusted] TikTok page in the login WebView (opt-in build)
[semi]      login child process ──► filtered snapshot
[trusted]   OS keyring (opt-in build: session snapshot)
[trusted]   update manifest signature
```

The two easiest boundaries to get wrong are **the parser** (attacker-controlled bytes that look
like JSON/HTML) and **the media pipeline** (attacker-controlled bytes that reach C code).

---

## 3. Findings

### S1 — Executing the WAF challenge would be a bypass — **Critical** — Mitigated by design

The challenge page references `dd9808.js` (E01). A native client must **never** evaluate it, emulate
its proof-of-work, or replay the resulting clearance. The classifier only records
`Fetch::Challenge { bytes: 1462 }` and stops.

**Residual risk:** a future contributor adds a "headless browser fallback". Mitigation: no web
engine dependency in the **default** build; CI grep for `webview`, `cef`, `chromium`, `playwright`,
`dd9808` with a single scoped exception for `crates/auth-webview` (opt-in build only);
`ADR-0011` review checklist. The opt-in login WebView is a *login surface*, not a WAF solver, and
CI asserts it has no challenge or signing code.

### S2 — Island parser denial of service — **High** — Mitigated by design

The island is a multi-hundred-KB JSON document inside HTML (E02: 457 KB page; `[U]` island size,
likely 200–400 KB). Risks: GB-scale nesting, huge strings, duplicate keys, deep arrays.

Mitigations: 4 MiB HTML cap, 4 MiB island cap, depth ≤ 128, reject non-UTF-8, parse with
`serde_json` (which has a recursion limit), and never clone the whole `Value` into `core`.

### S3 — HTML/JSON confusion and script breakout — **High** — Mitigated by design

The island is extracted from a `<script>` element. A naive regex can truncate at `</script>` inside
a JSON string or decode entities twice.

Mitigations: locate by id, take the raw text between the element bounds, do not HTML-decode before
JSON parsing, reject strings containing `</script` after parse only if the extractor was
ambiguous, and unit-test with adversarial fixtures. **Never** render parsed strings as HTML.

### S4 — Media URL leakage — **High** — Mitigated by design

`playAddr` URLs are bearer-like: possession grants access until expiry. They must not appear in:

* logs (including `tracing` at `info`),
* crash reports,
* the database in plaintext beyond the cache TTL,
* support bundles,
* the clipboard unless the user copies a **canonical** page URL (not a media URL).

Mitigation: a `MediaUrl` newtype whose `Debug`/`Display` redact the query string; CI grep for
`playAddr`/`UrlList` outside `web`/`media`; cache stores a hash + expiry, not the URL.

### S5 — SSRF via URLs supplied in JSON — **High** — Mitigated by design

Item JSON contains covers, avatars, media, and subtitle URLs. A malicious/compromised response
could point at `http://127.0.0.1:…` or a LAN host.

Mitigations: allow-list of hosts (`*.tiktokcdn.com`, `*.tiktokcdn-us.com`, `*.tiktok.com`,
`*.ibytedtos.com` as observed), HTTPS only, no redirects to non-allow-listed hosts, no
`file://`, no custom schemes, resolve-and-check for private IPs before connecting.

### S6 — Cache path traversal — **High** — Mitigated by design

Cache keys derived from URLs/ids can contain `..`, `:`, or absolute paths. Mitigation: keys are
**content hashes** (BLAKE3) or validated ids (`^[0-9]{1,25}$`), never raw URLs; the cache root is
canonicalised and every path is checked to remain under it.

### S7 — Decoder memory-safety — **High** — Open (inherent)

`openh264` is C. A malformed bitstream can, in principle, exploit it.

Mitigations: keep the crate current; fuzz the container parser; cap dimensions/bitrate/sample
count before decode; run the decoder in-process (v1) with `panic=abort`; consider a
process-isolated decoder for v2 if the threat model warrants it. **Accepted residual:** native
decoders are a memory-safety surface no Rust wrapper removes.

### S8 — Container parser DoS — **High** — Mitigated by design

A crafted `moov` can declare huge sample tables or a size that overflows. Mitigations: checked
arithmetic, bounded box counts, max 4 GB file size, max 100k samples, reject `mdat` before `moov`
without a size cap, fuzz target with a corpus of real prefixes.

### S9 — Text injection in comments/captions — **Medium** — Mitigated by design

TikTok text is plain text with `textExtra` ranges (E15/E20). The UI must render it as text, never
as HTML/Markdown. Linkification is by **validated ranges**, not by regex over arbitrary strings;
URLs open only with `https`. Caption WebVTT is parsed as cues, not as markup; `<` tags are
stripped, not interpreted.

### S10 — SQLite injection / corruption — **Medium** — Mitigated by design

Parameterised statements only; no string-built SQL; `foreign_keys=ON`; transactional migrations;
corrupt-file rename-and-recreate (never silently delete user data).

### S11 — Privacy leakage through logs and history — **High** — Mitigated by design

* Default log level `info`; `reqwest` pinned to `info` (its `trace` prints headers/URLs).
* Log ids and counts, not handles, captions, or URLs.
* History is local-only, clearable, and excluded from exports by default.
* No analytics SDK, no crash upload, no telemetry endpoint.
* A "support bundle" feature, if ever added, must be reviewed to exclude `ttwid`, URLs, and
  history.

### S12 — Phishing / credential collection — **High** — Mitigated by design

The **default** app never asks for a TikTok password, code, or cookie, and has no login form.

The **opt-in** authenticated build (`ADR-0015`) opens TikTok's own page in an isolated WebView.
Credential entry happens there, not in our UI; the app never receives the typed values and never
offers a "paste your cookie" box. This is both a security control and a trust signal. A native
credential form remains prohibited in every build.

**Residual:** a malicious *build* of the app could swap the URL. Code signing and reproducible
builds are the mitigation, not a runtime check.

### S13 — Deep links and share URLs — **Medium** — Mitigated by design

`share_url`, `profile_deep_link`, oEmbed HTML, and OS protocol handlers are untrusted. Validate
the host against the TikTok allow-list, refuse custom schemes, never build a shell command from a
URL, and never auto-open a link from page content without a user gesture.

### S14 — Update channel — **High** — Open

If auto-update ships: signed manifest, signature verified before applying, rollback protection,
TLS, and a manual mode that shows version + signature. Not designed yet; must be closed before any
auto-update.

### S15 — Dependency and native supply chain — **Medium** — Open

`cargo deny` (licences/bans/advisories), `cargo audit`, pinned `Cargo.lock`, vendored-build
provenance for `openh264` and any libmpv, no download-at-install. CI runs on a clean cache.

### S16 — Local data at rest — **Low** — Accepted

Same-user processes can read the DB/cache. Do not pretend to encrypt a cache with a key the app
also holds; document it. History clear must remove DB rows and cached assets.

### S17 — Resource exhaustion — **Medium** — Mitigated by design

A page with many 4 MB covers can exhaust memory. Decode at display size, cap decoded pixels and
in-flight decodes, cap feed items per parse, and evict aggressively.

### S18 — TLS and redirects — **Medium** — Mitigated by design

Certificate validation always on; no `danger_accept_invalid_certs`; redirect policy limited to
allow-listed hosts and ≤ 5 hops; HSTS respected by the client library.

### S19 — WAF false positives and retry behaviour — **Medium** — Mitigated by design

A challenge is not an error to retry. The client backs off, keeps the last good content, and
surfaces a state. No exponential-hammering, no IP rotation, no header mutation. This is both an
availability and a compliance control.

### S20 — Capability-map tampering — **Medium** — Mitigated by design

The map is compiled in, not a user-editable file. A user cannot enable a gated capability by
editing config. A debug-only override may exist for tests but is compiled out of release.

---

## 3A. Session-handoff threats (opt-in build only)

Added 2026-12-14. Full analysis with assets, trust boundaries, and release gates is in
`AUTHENTICATION_SECURITY_REVIEW.md`; this table is the summary that belongs in the main threat
model.

| Id | Threat | Severity | Status |
|---|---|---|---|
| S21 | Session cookie theft at rest | **Critical** | keyring only; disposable profile; no export |
| S22 | Session cookie leak via logs/errors/crash | **Critical** | redacted `Debug`, class-only errors, pinned log levels |
| S23 | Cross-account bleed (jar/client/cache) | **Critical** | per-account isolation + epoch fencing |
| S24 | Attestation capture/replay creeps in | **Critical (integrity)** | allow/deny policy, CI invariant, ADR review |
| S25 | Navigation escape / popup / download | **High** | allow-list, popups denied, downloads denied |
| S26 | DevTools or remote debugging on a live session | **High** | disabled in release, never enabled |
| S27 | TLS interception / certificate bypass | **Critical** | validation always on; errors terminal |
| S28 | Stale profile or orphan keyring chunks | **High** | delete-on-exit, startup sweep, meta-last commit |
| S29 | Repeated 2SV / account lockout | **Medium** | serialise logins, cap attempts, no auto-retry |
| S30 | Same-user malware reads keyring/memory | **High** | **accepted residual**; documented |

`[A]` The authenticated build's risk is dominated by **one** asset (the session) and **one**
mistake class (bleed). That is why `ADR-0016`'s isolation rules are invariants rather than
guidelines.

---

## 4. Carried forward from V1 (`SECURITY_REVIEW.md`)

| V1 id | Finding | V2 status |
|---|---|---|
| S1 | `client_secret` in a desktop binary | **N/A** — no Developer API in v1; if added, keep the V1 rule |
| S2 | Loopback redirect interception | **Deferred** — only if OAuth is ever added; constant-time `state` |
| S3 | Token leakage via logs | **Carried** as S4/S11, now about media URLs and `ttwid` |
| S4 | Keyring fallback | **Deferred** — no secret in v1 |
| S5 | Refresh rotation race | **Deferred** |
| S6 | Malicious API/CDN response | **Carried** as S3/S5/S9 |
| S7 | SQLite injection | **Carried** as S10 |
| S8 | Local file playback | **Carried** — only user-selected paths, canonicalised |
| S9 | Update channel | **Carried** as S14 |
| S10 | Native supply chain | **Carried** as S15 |
| S11 | Privacy of local data | **Carried** as S11/S16 |
| S12 | Impersonation/phishing | **Carried** as S12 |
| S13 | Malicious deep links | **Carried** as S13 |
| S14 | DoS via covers | **Carried** as S17 |
| S15 | Local enumeration | **Carried** as S16 |

---

## 5. The no-bypass policy as code

The following are build failures, not code-review notes:

1. No `webview`/`cef`/`chromium`/`playwright`/`selenium` dependency in the **default** build. The
   only exception is `crates/auth-webview` (opt-in feature), which hosts a login surface and
   contains no challenge, signing, or automation code.
2. No identifier matching `webmssdk`, `X-Bogus`, `X-Gnarly`, `msToken`, `signature` outside
   documentation, the `session` cookie **deny-list**, and classifier tests.
3. No `captcha`/`arkose`/`hcaptcha`/`recaptcha`/`turnstile` integration outside a classifier.
4. No cookie-injection API in the transport layer except `SessionHandle::from_snapshot`, which
   accepts only a policy-filtered snapshot captured by our own WebView; there is no paste/import
   path and no arbitrary `Cookie` header.
5. No `danger_accept_invalid_certs`, no `file://` media, no arbitrary redirect.
6. A test asserts the default capability map marks every gated capability `AccessControlled`.
7. A grep for `expose_secret` outside the `session`/`auth-webview` crates fails the build.

These are blunt on purpose. A false positive costs a rename; a signing implementation that slips
in costs the project's defensibility.

---

## 6. Secure defaults checklist

- [ ] `#![forbid(unsafe_code)]` everywhere except `media` (codec FFI) and `platform`.
- [ ] `#![deny(unsafe_op_in_unsafe_fn)]`; a safety comment per `unsafe`.
- [ ] No `unwrap`/`expect` outside tests (clippy denied).
- [ ] `panic = "abort"`; no unwinding across FFI.
- [ ] HTML/JSON/island/media size caps and depth limits.
- [ ] Host allow-list for every outbound URL; HTTPS only.
- [ ] Content-hash cache keys; canonicalised cache root.
- [ ] Media URLs redacted in `Debug`; never logged.
- [ ] Text rendered as text; links opened only on user gesture.
- [ ] SQLite parameterised; migrations transactional; corrupt DB recoverable.
- [ ] Logs: ids/counts only; rotation and size cap.
- [ ] Update: signed manifest, verified before apply.
- [ ] No analytics, no crash upload, no telemetry network.
- [ ] `cargo deny` + `cargo audit` + fuzz smoke in CI.
- [ ] Fuzz targets: `parser::island`, `parser::vtt`, `media::container`.

---

## 7. What this review does not protect against

* A compromised OS, keylogger, or browser.
* A malicious TikTok response that is well-formed and points at the wrong content.
* A vulnerability in a native decoder that is exploited before an update.
* Legal/contractual risk (`LEGAL_AND_COMPLIANCE.md`).
* The user deliberately exporting their own data.

---

## 8. Prototype review

The V1 prototypes (p01–p04) handled no real token, cookie, or user data; p01 implemented a
loopback callback with synthetic state, p02 synthetic records, p03 CPU frames, p04 a test-only
byte server. The V2 evidence campaign used only anonymous requests and saved public responses;
the fixtures contain real public comments and nicknames, so documents must not quote individuals
(`README.md` §5 note). p05/p06 are **designed, not executed**: when built they handle synthetic
cookies only and require a secrets-hygiene review before they are merged.

---

## 9. Conclusion

The **default** build's posture is simpler than V1's and dominated by **three** disciplines:

1. **Never cross the attestation boundary** (S1/S19, `ADR-0011`).
2. **Treat every response as hostile bytes** (S2/S3/S5/S7/S8/S9).
3. **Treat media URLs and viewing history as sensitive** (S4/S11).

For the default build, the removal of account credentials is a real reduction in risk. The new
risk is the parser and decoder surface, which is why fuzzing and size caps are not optional.

The **opt-in** authenticated build adds the session asset and the browser surface (§3A). It is not
a larger version of the same risk; it is a different risk class, and it is not the default for that
reason.

**Before beta:** close S14 (updates) and S15 (native provenance); keep S7 (decoder) under active
dependency review. S2/S3/S5/S6/S8 must have tests, not just designs.

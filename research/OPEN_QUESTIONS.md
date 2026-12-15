# Open Questions

**Status date:** 2026-12-14. Each question records why it matters, how it can be closed **without
crossing the project boundary**, and what decision would change if it were answered.

Legend: **OPEN** · **PARTIAL** (some evidence) · **CLOSED** (answered in V2) · **DEFERRED**
(outside v1).

---

## Q1 — What exactly distinguishes a WAF-challenged route from a served one?

**Status:** PARTIAL.
**Evidence:** `/foryou` 4/4 served (E02); `/@tiktok` served once then challenged (E03/E01); `/`,
`/@u/video/<id>`, nonexistent profile, and `?lang=en` challenged (E01). The challenge is 1,462 B
and route/rate-sensitive.
**Why it matters:** it decides which surfaces the client can rely on and how caching should be
scheduled. It is *not* a question about how to solve the challenge.
**How to close (allowed):** a low-rate, anonymous observation matrix over public routes, recording
only status/size/marker, over several hours and from one IP. No header mutation, no retries, no
solver.
**Would change:** the caching policy and the "first-run" experience; not the feasibility verdict.

---

## Q2 — Why is `webapp.user-detail.itemList` empty for `@tiktok` (1,526 videos)?

**Status:** OPEN.
**Evidence:** E03: complete user object, `stats`, `statsV2`, `itemList: []`.
**Hypotheses:** SEO deliberately omits the grid; the grid is client-fetched via `post/item_list`
(gated, E18); an A/B bucket controls it; the account is too large for SSR.
**How to close:** inspect other public profiles at low rate; compare island scopes; look for a
`seo.abtest` flag that correlates. No authenticated requests.
**Would change:** if any ordinary profile SSR-includes items, `ProfileGrid` moves from
ACCESS-CONTROLLED to FEASIBLE WITH LIMITATIONS, and the UI gains a grid for those profiles.

---

## Q3 — Is there a per-query suggestion route that is unsigned?

**Status:** OPEN.
**Evidence:** `/api/search/suggest/guide/` returns 10 items but appears to ignore `keyword`
(E17: `cat` and `travel` near-identical).
**Hypotheses:** the route is "trending/default"; the query-specific route needs signing or a
different parameter; the `group_id` selects a bucket.
**How to close:** read the search chunk/bundles for route names and parameter lists; probe only
routes that are already public, at low rate, with obvious parameters. Never add invented signing.
**Would change:** `SearchSuggestions` from FWL to FEASIBLE (real autocomplete), and the search UX.

---

## Q4 — Is there an unsigned item-detail route?

**Status:** OPEN.
**Evidence:** `/api/item/detail/` 0 B (E18); bundles contain `reflow/item/detail`,
`clips/item/detail`, `related/item_list` (E13, R26/R27).
**Why it matters:** deep links to items not in the feed sample would resolve natively.
**How to close:** probe the candidate routes anonymously, once each, and record. Do not iterate
parameters.
**Would change:** `VideoDetails` from FWL to FEASIBLE for arbitrary ids.

---

## Q5 — Does the For You sample rotate by region, day, or A/B bucket?

**Status:** PARTIAL.
**Evidence:** 4 requests in ~3 minutes returned the same 2 ids (E26); region VN/Singapore edge.
**How to close:** repeat at intervals (hours/days), record ids and `seo.abtest` values. This is
ordinary observation, not evasion.
**Would change:** cache TTL and the "sample" label; possibly the number of items.

---

## Q6 — Can the SSR sample ever contain more than 2 items?

**Status:** OPEN.
**Evidence:** `webapp.foryou.video.itemList` has 2 items; `seo.abtest` carries a `count: 50`
field (E02/E07).
**Hypotheses:** 2 is a hard SEO cap; the 50 is for a different scope; a cookie/bucket changes it.
**How to close:** compare islands across routes/regions and over time; inspect the SEO chunk.
**Would change:** the feed's useful length; if 50 were available, the sample would feel like a
real feed.

---

## Q7 — What is the maximum comment page size, and how deep can cursors go?

**Status:** PARTIAL.
**Evidence:** 5 per page observed (E15); `total: 2424`, `has_more`, `cursor`.
**How to close:** request `count` values that the web client itself uses (read from the bundle),
at low rate; stop on error. Do not brute-force.
**Would change:** the drawer's paging strategy and virtualisation window.

---

## Q8 — How deep do reply threads go?

**Status:** PARTIAL.
**Evidence:** two-level `reply_id` / `reply_to_reply_id` (E16).
**How to close:** inspect `reply_comment_total` and nested reply shapes in fixtures; one more
sample if needed.
**Would change:** thread rendering only; not feasibility.

---

## Q9 — What does LIVE require?

**Status:** DEFERRED / UNVERIFIED.
**Evidence:** `webcastApi`, `multi-guest-room`, `cinema-mode-live-content` chunks (E11); no request
made.
**Why deferred:** different media stack (likely HLS/WebRTC), different auth, higher risk.
**How to close (later):** a separate research phase; start with public LIVE pages and a single
media probe.

---

## Q10 — Is any content DRM-protected, and how is it signalled?

**Status:** UNVERIFIED.
**Evidence:** CSP lists ExpressPlay hosts (E14/M5); no DRM item observed.
**Why it matters:** if present, the client must refuse and link out
(`NATIVE_MEDIA_ARCHITECTURE.md` §10).
**How to close:** inspect CSP/report-only headers and item fields for a DRM flag; do not attempt
licence acquisition.
**Would change:** the refusal UX, not the architecture.

---

## Q11 — What is the real frame-path cost on representative hardware?

**Status:** OPEN.
**Evidence:** p03 conversion timings (16.39 ms scalar / 4.18 ms 4-thread at 1080p); host GPU is a
GT 420 (Fermi), not representative.
**Why it matters:** it decides 30 vs 60 fps and whether software decode is enough
(`ADR-0013`).
**How to close:** run the phase-0 spike on at least one integrated GPU and one discrete GPU from
the last ~5 years; record upload, convert, decode, RSS.
**Would change:** renderer/backend choice, resolution cap, and the fps target.

---

## Q12 — Would an official API grant close any gated capability?

**Status:** OPEN (no credentials).
**Evidence:** V1's 35-row official-API matrix (`TIKTOK_OFFICIAL_API.md`) has no feed, comments, or
media route.
**How to close:** apply for developer access and compare the granted scopes; this is a business
process, not a probe.
**Would change:** `FeedPagination`, `SearchResults`, writes — only if a route exists and is
granted. The architecture already supports an additive `PageSource`.

---

## Q13 — What do the consumer Terms actually say?

**Status:** OPEN.
**Evidence:** V1/V2 quoted only the Developer Terms; consumer Terms were not fetched
(`LEGAL_AND_COMPLIANCE.md` §12, finding L1).
**Why it matters:** it is the difference between "unclear" and "prohibited" for the public-web
data plane.
**How to close:** fetch the consumer Terms and the regional variants with dates; have counsel
quote the relevant clauses.
**Would change:** distribution strategy and the risk register, **not** technical feasibility.

---

## Q14 — Which jurisdiction and distribution model apply?

**Status:** OPEN.
**Why it matters:** copyright, computer-misuse, and anti-circumvention rules differ; a private
prototype and a public binary are different risk profiles.
**How to close:** a written product decision + counsel.
**Would change:** the release gate, branding, and whether a public build is viable.

---

## Q15 — What is the exact media URL lifetime and refresh behaviour?

**Status:** PARTIAL.
**Evidence:** `x-expires` observed as a future epoch (~2 days); `UrlList[0]` works, `UrlList[2]`
403 (E19).
**How to close:** record the expiry delta across several items; test an expired URL once from a
fresh page. No guessing of signatures.
**Would change:** cache TTLs and the "re-derive from a fresh page" policy.

---

## Q16 — What is the complete CDN host allow-list?

**Status:** PARTIAL.
**Evidence:** `v16-webapp.tiktok.com`, `p16-common-sign.tiktokcdn.com`,
`p19-common-sign.tiktokcdn.com`, `*.ibytedtos.com` observed; more may appear per region.
**Why it matters:** SSRF protection (S5) and cache correctness.
**How to close:** collect hosts from fixtures across regions; default-deny and log a rejected
host rather than widening silently.
**Would change:** the allow-list, not the design.

---

## Q17 — Are captions fetchable, and in which formats?

**Status:** UNVERIFIED.
**Evidence:** `subtitleInfos[]` / `claInfo.captionInfos[]` carry `webvtt` URLs (E20); not fetched.
**How to close:** fetch one URL with Range, record the container and cue format.
**Would change:** the caption parser scope; the feature is already FWL.

---

## Q18 — Is `/api/search/trending_list/` unsigned?

**Status:** OPEN.
**Evidence:** bundle-only (R24); not probed.
**Why it matters:** it would give a real "trending" surface for the search page.
**How to close:** one anonymous request, record the response.
**Would change:** the search empty state from "no data" to a real trending list.

---

## Q19 — Does the chosen UI framework pass the accessibility gate?

**Status:** OPEN.
**Evidence:** `ADR_0002` chooses egui with a Slint escape hatch; no a11y audit run.
**How to close:** a phase-6 audit with a screen reader and keyboard-only pass; label every
custom-painted widget.
**Would change:** the UI framework decision (`ADR-0001` / `ADR_0002`).

---

## Q20 — How stable is `ttwid`, and should it be persisted?

**Status:** PARTIAL.
**Evidence:** 127 chars, 1 year, HttpOnly/Secure/SameSite=None (E14); comments work without it.
**How to close:** observe whether SSR data changes with/without the cookie; measure reissue.
**Would change:** whether the app persists an anonymous id at all; the default could be
"ephemeral".

---

## Q21 — Is oEmbed rate-limited or restricted?

**Status:** OPEN.
**Evidence:** 542 B JSON, 200 (E06).
**How to close:** a handful of requests with valid URLs; record headers.
**Would change:** whether embed previews are fetched on demand or only on user action.

---

## Q22 — Which bundle routes are ads/analytics and must be ignored?

**Status:** OPEN.
**Evidence:** 203 `/api/…` paths (E13), including `ad`, `slardar`, `mon`, `log`, `event`.
**Why it matters:** the client should not call telemetry/ads endpoints at all.
**How to close:** classify the route list by name and by call site in the bundles; add an explicit
deny-list.
**Would change:** the transport allow-list, not the product scope.

---

## Q23 — Why do gated routes return an empty body rather than an error?

**Status:** PARTIAL.
**Evidence:** `item/detail` 0 B; `recommend/item_list` `{"status_code":0}`; `following` 400 (E18).
**Hypotheses:** the edge strips the response; a missing parameter yields an empty 200; the route
expects a POST.
**How to close:** compare request methods and content types the web client uses (read from the
bundle), without adding signing.
**Would change:** error classification and the capability copy; not the gate itself.

---

## Q24 — Is the successful `/@tiktok` response cacheable/CDN-served on repeat?

**Status:** OPEN.
**Evidence:** one success then three challenges (E03/E01).
**How to close:** observe `cache-control`, `age`, and `x-cache` headers on a success; retry after
a cool-down, not immediately.
**Would change:** how the profile view warms its cache.

---

## Q25 — Does the official TikTok app expose a deep-link scheme the client should honour?

**Status:** DEFERRED.
**Why it matters:** OS-level link handling could route `tiktok.com` URLs to our app.
**How to close:** documentation/OS registration research; it is a product decision, not a network
probe.
**Would change:** installer configuration only.

---

## Q26 — What is the exact signed-in cookie set required for a native session?

**Status:** OPEN.
**Why it matters:** the allow-list in `SESSION_MANAGEMENT_DESIGN.md` §3 is a hypothesis; too narrow
and the session fails, too broad and attestation artefacts creep in.
**How to close:** authorized test account; start from the identity allow-list, add one deferred
cookie at a time, record whether the request class changes. Never add a deny-listed cookie.
**Would change:** the policy table and `POLICY_VERSION`; not the attestation boundary.

---

## Q27 — What are the real session TTL, idle timeout, and rotation semantics?

**Status:** OPEN.
**Evidence:** `sid_tt` 2 months, `ttwid` 1 year (E28); server-side idle timeout unknown.
**How to close:** authorized account, daily probe over several weeks, record `Expired` transitions.
No forced re-login and no token refresh.
**Would change:** probe cadence and the "expired" copy; not the storage model.

---

## Q28 — Is there a server-side logout the client may call?

**Status:** OPEN.
**Why it matters:** local delete does not revoke a stolen session.
**How to close:** observe the web client's logout request with an authorized account; if it needs
only cookies + CSRF, document it. Do not re-inject cookies into a WebView to click it.
**Would change:** whether "sign out" can promise remote revocation; until then it cannot.

---

## Q29 — Does QR login complete inside a desktop WebView?

**Status:** OPEN.
**Evidence:** `qrcode-react` chunk and i18n strings (E11); mechanism standard.
**How to close:** authorized account; scan with a signed-in phone; record landing and cookie set.
**Would change:** whether QR is offered as a primary method on desktop.

---

## Q30 — Does TikTok Web offer passkey login on desktop, and do the WebViews support it?

**Status:** OPEN.
**Evidence:** passkey chunks (E11); support page is mobile-framed (E29); WebView2/WKWebView/WebKitGTK
WebAuthn support is platform-version dependent.
**How to close:** authorized account + platform matrix; record whether the button appears.
**Would change:** whether passkeys are advertised at all. The design never depends on them.

---

## Q31 — Which third-party providers work inside each platform WebView?

**Status:** OPEN.
**Evidence:** Google blocks embedded user agents (E30); Apple/Facebook/LINE/Kakao `[U]`.
**How to close:** authorized accounts; record the provider's error page verbatim (class only).
**Would change:** the consent copy and the method list; never a workaround.

---

## Q32 — Does a captured session work for native HTTP requests?

**Status:** OPEN — the central unknown.
**Why it matters:** if TikTok binds sessions to browser-refreshed attestation, the mode is pointless.
**How to close:** authorized account; probe `/foryou` and one gated route with the captured jar;
record `HTML` / `Challenge` / `Empty` / `Redirect`.
**Would change:** `ADR-0015` itself — a negative result withdraws the mode.

---

## Q33 — Does an authenticated session unlock personalised or paginated SSR content?

**Status:** OPEN.
**Evidence:** E18 shows gated routes empty even with an anonymous session; attestation is independent.
**How to close:** authorized account; compare `/foryou` island before/after login; try one gated page.
**Would change:** capability rows, not the boundary. Expected: still gated.

---

## Q34 — How does the WAF treat a session-bearing native request?

**Status:** OPEN.
**Why it matters:** the probe and every feed request must classify correctly.
**How to close:** authorized account; low-rate requests; record stub size/marker.
**Would change:** probe policy and cache fallback; no retry changes.

---

## Q35 — What are the practical keyring entry-size limits per OS?

**Status:** OPEN.
**Why it matters:** chunk size and max snapshot size depend on it.
**How to close:** p06 on Windows/macOS/Linux; binary-search the failure point with synthetic blobs.
**Would change:** `CHUNK` and `MAX_CHUNKS` constants.

---

## Q36 — How should multi-account work on macOS < 14?

**Status:** OPEN.
**Evidence:** `WKWebsiteDataStore` per-profile identifiers require macOS 14+; older versions share
the default store (E34 note).
**How to close:** p05 on macOS 13; test two profiles and inspect isolation.
**Would change:** minimum OS for multi-account, or refuse it with an explanation.

---

## Q37 — Is Secret Service available on the Linux targets, and what happens without it?

**Status:** OPEN.
**How to close:** desktop and headless runs; p06; verify fail-closed.
**Would change:** whether Linux defaults to session-only; never a plaintext fallback.

---

## Q38 — How often does 2SV fire on a fresh WebView profile?

**Status:** OPEN.
**Evidence:** trusted devices exist (E29); disposable profiles are always "new".
**How to close:** authorized account; log in three times over a week; record challenge types.
**Would change:** UX copy, attempt caps, and whether a profile-retention option is reconsidered
(it is currently rejected for security).

---

## Q39 — Can the native probe learn the account's `uniqueId` without scraping?

**Status:** OPEN.
**Why it matters:** account labelling and `AccountMismatch` detection.
**How to close:** authorized account; inspect the signed-in island for user identity fields.
**Would change:** account labels and mismatch handling; never credential handling.

---

## Q40 — Will counsel permit any authenticated distribution?

**Status:** DEFERRED (business/legal decision).
**Evidence:** consumer Terms §5/§7A are adverse (E27).
**How to close:** written opinion for target jurisdictions and distribution model.
**Would change:** everything about Phase 8; nothing about Phase 0–7.

---

## Summary

| Status | Questions |
|---|---|
| CLOSED | none (V2 answered the feasibility questions, not the edge's internals) |
| PARTIAL | Q1, Q5, Q7, Q8, Q15, Q16, Q20, Q23, Q24 |
| OPEN | Q2, Q3, Q4, Q6, Q11, Q12, Q13, Q14, Q18, Q19, Q21, Q22, Q26–Q39 |
| DEFERRED / UNVERIFIED | Q9, Q10, Q17, Q25, Q40 |

**None of the open questions blocks the anonymous v1 scope.** They affect polish, cache policy, and
the legal/distribution decision. The one that could change an ADR is **Q11** (frame-path
performance); the one that could change the product's legality is **Q13/Q14**.

**Q26–Q39 block Phase 8 only.** They require an authorized account and cannot be closed by more
anonymous observation. **Q32 is the one that can withdraw `ADR-0015`:** if a captured session
cannot make a native request, the authenticated mode has no purpose. **Q40 gates distribution**
regardless of engineering.

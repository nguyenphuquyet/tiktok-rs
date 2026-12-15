# Legal and Compliance Analysis

> **This is engineering research, not legal advice.** It records what TikTok's published terms
> say, with quotations and dates, and derives engineering constraints. A lawyer must review any
> shipping decision. Where a conclusion depends on enforcement practice rather than text, that is
> stated.

**Observed:** 2026-12-14. Primary sources fetched that day; TikTok's "last modified" dates are
given per clause set.

---

## 1. The governing documents

| Document | URL | Version observed |
|---|---|---|
| TikTok Developer Terms of Service | `https://www.tiktok.com/legal/page/global/tik-tok-developer-terms-of-service/en` | **Last modified Dec 26, 2025** |
| App Review Guidelines | `https://developers.tiktok.com/docs/en/app-review-guidelines` | Last updated 2026-11-30 |
| Login Kit — Desktop | `https://developers.tiktok.com/docs/en/login-kit-desktop` | 2026-11-26 |
| Manage OAuth Access Tokens | `https://developers.tiktok.com/docs/en/login-kit-manage-user-access-tokens` | 2026-11-30 |
| Display API (overview / get started / objects) | `https://developers.tiktok.com/docs/en/display-api-overview` | 2026-11-26 |
| Embed Player | `https://developers.tiktok.com/docs/en/embed-player` | 2026-12-07 |
| Rate Limits | `https://developers.tiktok.com/docs/en/tiktok-api-v2-rate-limit` | 2026-11-30 |

---

## 2. The clauses that decide the product

All quotations are from the Developer Terms (Dec 26, 2025), §III.3.

### 2.1 Reverse engineering — III.3(a)

> "distribute, license, transfer, directly or indirectly sell, rent, syndicate, lend, copy, modify,
> **reverse engineer, decompile, or otherwise alter**, in whole or in part, the TikTok Developer
> Services, or TikTok Services or any derivative works thereof"

**Engineering consequence.** Reimplementing the web client's request signing, deobfuscating the
player bundle, or extracting media URLs from the web app is reverse engineering. A native client
built that way is in breach regardless of how clean the code is.

### 2.2 Bypassing access measures — III.3(m)

> "**bypass, circumvent or attempt to bypass or circumvent any measures** we may use to prevent or
> restrict access to the TikTok Developer Services or TikTok Services"

**Engineering consequence.** The SlardarWAF JS challenge observed on `www.tiktok.com`
(`TIKTOK_WEB_ARCHITECTURE.md` §2) is exactly such a measure. Solving it programmatically, or
replaying a clearance cookie, is circumvention. This project made no attempt, and the architecture
forbids it.

### 2.3 Competing / replicating — III.3(p)

> "**use the TikTok Developer Services or TikTok Information to compete with or replicate any
> TikTok Services.** (This restriction will not apply to Developer's use of the Data Portability
> API)"

**Engineering consequence.** This is the broadest clause and the one that decides the product
shape. A desktop client that reproduces the For You feed, search, comments, and native playback is
a replication of TikTok Services. The clause has a single carve-out (Data Portability), and it is
not a feed or a player.

`[H]` (H) "Replicate" is not defined. A conservative reading covers any client whose primary
purpose is to consume TikTok content outside TikTok's own surfaces. A creator-dashboard that
shows *your own* videos with an embed hand-off is much easier to defend than a general viewer.

### 2.4 Everything not expressly authorised — III.3(r)

> "use TikTok Developer Services or TikTok Services in any manner that is not expressly authorized
> under these Developer Terms"

**Engineering consequence.** The default is prohibition. Features must be traceable to a
documented capability (`API_CAPABILITY_MATRIX.md`), not to "the endpoint responded".

### 2.5 Excessive use — III.3(g)

> "exceeds reasonable request volume, constitutes excessive or abusive usage"

**Engineering consequence.** A per-endpoint token bucket is not only polite; it is a compliance
control. Prefetching an entire feed, or retry storms, can breach this clause even on documented
endpoints.

### 2.6 App review — III.1

> "TikTok may require you to submit the Application for review and approval by TikTok prior to
> distribution to End Users. If you make any changes to the Application after approval by TikTok,
> you must resubmit the Application to TikTok."

**Engineering consequence.** The app's *distribution* is gated, not just its API key. A shipped
build that differs from the reviewed build is a breach. This affects release engineering: version
discipline, change logs, and re-review are product processes.

### 2.7 App review guidelines — eligibility

> "Apps must not be for private or personal use."
> "Apps that are still in development or testing will not be approved."
> "A valid official website … You must have an externally facing fully developed website."
> "At least one demo video that shows the complete end-to-end flow …"

**Engineering consequence.** A personal desktop client cannot pass review. A distributable
product needs: a website, a privacy policy, a ToS, a demo, and a purpose that is not "a better
TikTok viewer". This is a *product* gate that no amount of engineering removes.

**Also noted `[F]`:** the iOS and Android sections require App Store / Play Store publication;
there is **no** corresponding desktop requirement. `[U]` whether a desktop-only app is acceptable
without any store listing.

---

## 3. Media: what the Display API actually licenses

`[F]` The Display API returns metadata and two embed mechanisms (`embed_link`, `embed_html`). The
documentation's own instructions are:

> "Use the URLs in `embed_link` to open webviews and display videos as needed."
> "Open a web view with the url `embed_link` to consume the video on user clicks."

**Reading:**

1. The grant covers **displaying metadata** and **embedding TikTok's player**.
2. It does **not** grant a right to obtain the underlying media file, decode it yourself, cache it,
   or play it in your own pipeline. No such right is offered anywhere in the documents reviewed.
3. Downloading or re-hosting a video would be reproduction of user-generated content, requiring
   rights from the creator and/or TikTok — not from the API terms.

**Engineering consequence.** `PlaybackSource::Unavailable` is not a technical limitation; it is
the legally correct default (`TIKTOK_DATA_MODELS.md` §2.2). A native player for TikTok-hosted media
requires a separate agreement with TikTok, not a cleverer client.

`[H]` (M) The 6-hour TTL on `cover_image_url` and the per-domain limits on the embed player are
consistent with a "display, don't archive" intent; caching covers locally for UI responsiveness is
reasonable, archiving them is not.

---

## 4. Privacy

| Obligation | Applies because | Engineering requirement |
|---|---|---|
| GDPR / UK GDPR | EU/UK users; local processing still counts if data relates to identifiable people | data minimisation, local-only by default, export/delete, lawful basis for any server (broker) |
| CCPA/CPRA | California users | disclosure, deletion, no sale (there is no sale) |
| TikTok ToS III.3(h) | forbids building profiles/databases about individuals from TikTok data | no author-level analytics, no cross-user aggregation, no fingerprinting |
| App Review privacy policy | required by review | a real policy describing the broker, tokens, and logs |

**Design consequences `[F]`/`[A]`:**

* The broker (if built) processes `open_id` and tokens → it needs a privacy policy, retention
  limits, and preferably blind storage (tokens wrapped to a device key).
* Logs default to ids/counts; descriptions and handles are never logged.
* "Clear history" must delete `playback`, `asset`, and cache files, and be honest about backups.
* No third-party analytics SDK. Local metrics only.
* Crash reporting, if added, must scrub tokens and URLs with query strings (signed URLs are
  bearer-like).

---

## 5. Open-source licence obligations

| Component | Licence | Obligation | Risk |
|---|---|---|---|
| **ytm-rs** (reference only) | GPL-3.0-only | none if no code is copied; **copyleft if copied** | **High** — do not copy (`YTM_RS_ARCHITECTURE_AUDIT.md` §8) |
| **libmpv** | GPLv2+ or LGPL-2.1+ with `--enable-lgpl` | ship licence text, offer source, allow relinking | **High** if a GPL build is linked |
| **FFmpeg** (inside mpv) | LGPL-2.1+; GPL if `--enable-gpl` | same as above; avoid GPL-only components | Medium |
| **GStreamer** (if chosen) | core/base/good LGPL-2.1+; `ugly` GPL | plugin allow-list per platform | Medium |
| **Slint** | GPLv3, or royalty-free "Individual"/paid tiers | source disclosure under GPLv3; otherwise tier compliance | **Medium** — business decision |
| **OpenH264** | BSD, but Cisco binary licence covers only Cisco-built binaries | build from source or accept MPEG-LA terms | Medium (fallback only) |
| **Rust crates** | MIT/Apache-2.0/BSD/ISC/MPL-2.0 | attribution file | Low |

`[F]` Slint pricing observed 2026-12-14: GPLv3 (must share source), free **Individual**
royalty-free tier for proprietary desktop/mobile/web with 100 devices/year, paid tiers for
organisations by size, no per-device royalty on desktop. A solo developer distributing a
proprietary binary is inside the free tier; a company is not.

`[F]` `render.h` (mpv) is ISC-licensed; the mpv *core* is not. The render API header licence does
not license the library.

**Deliverable requirement:** a `THIRD_PARTY_NOTICES.md` generated in CI, plus `third_party/` build
manifests with hashes, before any distribution.

---

## 6. Project licence choice

`[U]`/business decision. The constraints:

* If TikTok-RS is **GPL-3.0**, ytm-rs code reuse and GPL mpv/FFmpeg builds become legal — but the
  product must ship source and cannot be sold as proprietary. Not recommended: it solves licence
  problems by giving up the product.
* If **proprietary**, no ytm-rs code, LGPL-only media stack, and a Slint tier must be purchased or
  the free Individual tier relied on (which has a device/year ceiling).
* If **MIT/Apache-2.0** (permissive open source), the same media constraints apply as proprietary,
  plus the Slint GPLv3 option becomes attractive *for the UI only* if the whole app is GPL — which
  it would not be. So: permissive app + LGPL mpv + paid/Individual Slint.

`[H]` (M) The cleanest legal shape for a distributed product is: proprietary or permissive
application code, LGPL libmpv build, and a commercial/Individual Slint licence. That is the
assumption in `TECHNOLOGY_SELECTION.md`.

---

## 7. Trademark and branding

`[F]` ToS II.2 grants a limited licence to display the TikTok logo "in accordance with TikTok's
Brand and Use Guidelines".

`[F]` App Review: "The name should not include a reference to social media companies (for example,
'TikTok app')." and the app "must not imply any inaccurate affiliation" (III.3(o)).

**Consequence:** the working name "TikTok-RS" is a *research* name. A shipped product cannot be
called "TikTok Desktop", cannot use the logo as its icon, and must state clearly that it is not
affiliated with TikTok. Use "for TikTok" phrasing only if the brand guidelines permit it; safer to
avoid the mark in the product name entirely.

---

## 8. Distribution and platform rules

| Concern | Status |
|---|---|
| Code signing (Windows Authenticode, Apple notarisation) | required in practice; not a TikTok rule |
| Microsoft Store / Mac App Store policies | `[U]` — Apple's guidelines on third-party social clients are stricter than TikTok's |
| Export controls | TLS/crypto is standard; no custom crypto, so ordinary notification rules apply `[A]` |
| Age rating | a video feed implies mature content; an age gate is a product requirement, not just a store one |
| DMCA / notice-and-takedown | the app displays TikTok-hosted content via embed → TikTok is the host; caching metadata is not hosting `[H]` (M) |

---

## 9. What this project will not do (binding)

These are not preferences; each maps to a clause above. **V2 clarifies items 3–4:** the project
does not replicate the personalised/paginated service or redistribute media; whether it may
display a public SEO sample and play publicly served bytes is the subject of legal review (§12–§17),
not something this list decides. The no-bypass items (1, 2, 5–8) are unchanged and absolute.

1. No reverse engineering of the web client, player bundle, or signing algorithms — III.3(a).
2. No bypass of WAF, CAPTCHA, rate limits, or device verification — III.3(m).
3. No attempt to reproduce the **personalised, paginated** For You feed, search results, or
   engagement features — III.3(p). A public, server-rendered sample is a separate legal question
   (§13), not an engineering assumption.
4. No downloading for archive, re-hosting, or redistribution of TikTok-hosted media. Native
   playback is local and transient; its permissibility is a licensing question (§15), not a
   granted right.
5. No collection of TikTok passwords or credentials in-app — phishing/security (§S12).
6. No profiling of other users or building databases about individuals — III.3(h).
7. No `client_secret` in a distributed binary — documented security model.
8. No copying of ytm-rs source — GPL-3.0.

> **V2 note on §10.** The checklist below is the **V1 Developer-API** compliance path (registered
> app, broker, Slint tier). It does not describe the V2 anonymous client. The V2 release gates are
> in `IMPLEMENTATION_ROADMAP.md` §9 and the addendum below; keep this list only if an official-API
> workstream is approved.

---

## 10. Compliance checklist (for a future release)

- [ ] Registered app, approved for Login Kit + Display API, scopes minimised.
- [ ] Public website, privacy policy, ToS, support contact.
- [ ] Demo video of the end-to-end flow; sandbox demo if first review.
- [ ] Token broker deployed, with retention policy and blind storage.
- [ ] `THIRD_PARTY_NOTICES.md` + LGPL source offer + build manifests.
- [ ] Slint tier confirmed in writing (Individual eligibility or paid plan).
- [ ] Privacy policy covers: tokens, `open_id`, local history, logs, broker.
- [ ] Data export / delete implemented and tested.
- [ ] Rate-limit token buckets per endpoint, with backoff and user-visible state.
- [ ] No undocumented endpoint in the codebase (CI grep for `tiktok.com/api/`).
- [ ] Branding review: name, icon, "not affiliated" notice.
- [ ] Age rating and content policy.
- [ ] Re-review triggered by any post-approval change (III.1).

---

## 11. Bottom line (V1 framing — corrected in §12–§17)

The technical research found a wall; the legal review explains why the wall is there. TikTok's
terms reserve the feed, the media, and the replication of the service for TikTok, and offer a
narrow, documented surface for third parties: **identity, your own public videos, their metadata,
covers, and an embeddable player**. A compliant desktop product is therefore a *companion*, not a
client. Any design that pretends otherwise is betting the project on a clause that says the
opposite.

> **V2 correction.** The paragraph above is a correct reading of the **Developer Terms applied to a
> Developer-API product**. It is not a general proof that a native client is unlawful, and V1 was
> wrong to let it decide the product objective. The objective is now fixed independently; this
> document assesses legal risk, it does not set scope. See §12–§17.

---

# V2 addendum — legal analysis for a standalone client

Added: 2026-12-14. This addendum does not delete the V1 analysis; it separates two questions that
V1 conflated:

* **Q-A:** May a third party use TikTok's *Developer Services* (the official APIs) to build this
  product? → V1 answered this well.
* **Q-B:** May a third party build a native client that reads TikTok's *public web surface*?
  → This is a different question, governed by different documents, and it is **legally unclear**.

Engineering feasibility is decided in `TECHNICAL_FEASIBILITY_MATRIX.md` and is not affected by
this section.

---

## 12. Which terms apply to which activity

| Activity | Governing document (as observed) | Status |
|---|---|---|
| Calling `open.tiktokapis.com` with an app credential | Developer Terms (Dec 26, 2025) + App Review Guidelines | **Clear prohibition/limits**, as analysed in §2 |
| Using the consumer web/app as a user | TikTok Terms of Service (consumer), last updated 2025-12-01 | **Fetched 2026-12-14 (E27)**; §5 is adverse to third-party clients — see §13 and §18 |
| Reading public HTML pages with a script | Consumer Terms + `robots.txt` + copyright + computer-misuse law | **LEGALLY UNCLEAR** |
| Reading undocumented `/api/…` routes | Same, plus "unauthorised access" theories | **LEGALLY UNCLEAR / higher risk** |
| Fetching MP4 bytes from a CDN URL handed out in HTML | Same, plus reproduction/communication rights | **LEGALLY UNCLEAR**, media rights separate |
| Circumventing WAF/CAPTCHA/signing | Developer Terms III.3(m); consumer terms; anti-circumvention | **Prohibited by project policy**; likely breach |
| Decrypting DRM | Anti-circumvention law (DMCA §1201, EUCD §6, etc.) | **BLOCKED by law** in most jurisdictions |

**Finding L1 (fact, corrected 2026-12-14).** V1 quoted only the Developer Terms. The consumer Terms
of Service were not fetched in V1. **They were fetched on 2026-12-14** (E27), and this addendum now
quotes them; §13 and §18 replace the earlier "not retrieved" position. The correction matters
because the consumer Terms are **more adverse** than the conditional assessment in §13 assumed.

**Finding L2 (assessment).** A client that never registers an app, never uses a `client_secret`,
and never calls `open.tiktokapis.com` is not obviously a "Developer" at all. Applying the
Developer Terms to it is a category error — but it does not make the activity permitted; it moves
the question to the consumer Terms and to ordinary law.

---

## 13. Consumer Terms and public web access

`[F]` The consumer Terms of Service were fetched on 2026-12-14
(`https://www.tiktok.com/legal/page/row/terms-of-service/en`, last updated **1 December 2025**,
E27). The provisions that matter to this project are not hypothetical:

| Clause | Substance (recorded from the fetched page) | Engineering consequence |
|---|---|---|
| §5 | prohibits reverse engineering; prohibits bypassing or circumventing access measures; prohibits **incorporating the Services into another program or product**; prohibits automated scripts / bot-like access | a third-party native client that reads TikTok and presents it is the target of this clause, independent of how it logs in |
| §7A | prohibits downloading or displaying TikTok Content **without prior written consent** | even the anonymous read/playback surface is conditioned on consent the project does not have |
| General licence | a limited licence to use the Services **as a user**, not a licence to build a client on top of them | "the endpoint answered" is not permission |

**Engineering consequence (no longer conditional).** The text is **adverse** to the product:

* reading public pages is a **contract-risk** activity even when no technical control blocks it;
* caching content beyond a transient display window increases exposure;
* redistribution of media is a **copyright** question independent of the Terms;
* a "personal use" argument is a mitigation, not a licence;
* the isolated-WebView login does not cure any of this — it changes *how* the session is obtained,
  not whether a third-party client may exist.

This is why the architecture keeps caching local, transient, and clearable (`NATIVE_MEDIA_
ARCHITECTURE.md` §8), and why it never re-hosts or shares media.

**Finding L3 (assessment, revised).** The honest legal position is now: **the consumer Terms
prohibit the core behaviour in plain text; enforceability, jurisdiction, and any available
permission are counsel's questions, not engineering's.** The project must not describe the client
as "permitted", "compliant", or "legally safe". A lawyer must decide whether a private,
non-distributed prototype is acceptable, and whether any distribution model can be licensed.

---

## 14. Undocumented interfaces and "unauthorised access"

The verified open reads (`comment/list`, `comment/list/reply`, `search/suggest/guide`) are
undocumented `/api/…` routes (E15–E17). They return data to an anonymous client with no
authentication. That fact matters legally and technically:

* **Technically:** it shows the route is not access-controlled for reads.
* **Legally:** "the endpoint answered" is not permission. Computer-misuse statutes (CFAA in the
  US, Computer Misuse Act in the UK, similar provisions elsewhere) turn on authorisation, and a
  public endpoint with no authentication is usually *not* "without authorisation" — but the case
  law is fact-specific, and a terms breach can be argued separately.

**Finding L4 (assessment).** The risk profile is layered:

| Behaviour | Technical status | Legal risk (assessment) |
|---|---|---|
| GET a public SSR page | open | low–medium (terms/robots) |
| GET an unsigned JSON read route | open | medium (undocumented, terms) |
| GET a signed/gated route without signing | blocked | attempting to sign → high |
| POST a write without a session | blocked | attempting to obtain a session → high |
| Fetch media bytes from a handed-out CDN URL | open | medium–high (copyright/terms) |
| Re-host or redistribute media | n/a | **high** (copyright) |

The project stops at the first "blocked" row (`ADR-0011`).

---

## 15. Media, DRM, and anti-circumvention

1. **Progressive MP4 is not DRM.** The observed `playAddr` responses are plain `video/mp4` with
   `Range` (E19). Playing them locally is a copyright/terms question, not an anti-circumvention
   question.
2. **DRM content is different.** The CSP lists ExpressPlay hosts (E14/M5). If an item is
   licence-protected, decrypting it would violate anti-circumvention law in most jurisdictions.
   The client refuses and links out (`NATIVE_MEDIA_ARCHITECTURE.md` §10).
3. **No re-hosting, no download library, no export.** Playback is local and transient. A "save
   video" feature is a copyright decision, not a UI toggle, and is out of scope.
4. **Covers and avatars** are cached for display only, at display size, with expiry.

**Finding L5 (fact/assessment).** The V1 claim "native decoding requires a separate agreement" is
too strong as a *technical* statement and correct as a *risk* statement. V2 separates them: the
client can decode; whether it may is a licensing question.

---

## 16. CAPTCHA, WAF, and third-party processors

* The WAF/CAPTCHA surfaces observed are Arkose, hCaptcha, reCAPTCHA, captchami, and TikTok's own
  Slardar challenge (E01, E14). Interacting with them programmatically would engage **their**
  terms as well as TikTok's.
* The project never solves, farms, or relays a challenge. It detects the challenge page, stops,
  and reports a capability state.
* If a human ever completes a challenge in a real browser, the resulting clearance is **not**
  imported into the app. No cookie replay.

---

## 17. V2 bottom line

| Question | Answer |
|---|---|
| Is a standalone native client technically buildable? | **Yes** — see `FINAL_RESEARCH_REPORT.md` |
| Is it permitted by TikTok's Developer Terms? | **No, if it uses Developer Services to replicate the service** (III.3(p)) |
| Is it permitted by the consumer Terms? | **No for a third-party client** — §5 prohibits incorporating the Services into another program and automated access; §7A conditions display on written consent (E27). Enforceability is counsel's question, permission is absent |
| Is reading public pages a crime? | **Generally not**, absent circumvention; contract and copyright exposure is now clearly engaged |
| Is media playback lawful? | **Adverse / unclear** — depends on licence, jurisdiction, and whether it is transient/local; §7A is on point |
| Is DRM circumvention lawful? | **No** in most jurisdictions; refused |
| Can this package green-light distribution? | **No.** It can only say: engineering is feasible; legal review is a prerequisite, not a formality |

**Recommendation.** Proceed with research and a private, non-distributed prototype. The consumer
Terms are now obtained (E27); before any public distribution: a written counsel opinion for the
target jurisdictions, a media-rights position, and a trademark/branding review. Do **not** present
this document as legal advice, and do not let "others do it" stand in for permission.

**Finding L6 (process).** The project's own no-bypass policy (`ADR-0011`, `ADR-0014`) is stricter
than the law may require. That is deliberate: it keeps the engineering defensible while the legal
question is open, and it ensures the product does not depend on a control it may later have to
remove.

**Capture hygiene for the public tree (2026-12-15).** The repository is public. The root
`.gitignore` excludes the captured third-party JavaScript bundles (`research/fixtures/web/bundles/`
and `bundle_webapp-desktop.js`) and the raw anonymous session captures (`foryou_headers.json` and
`observations.json`, which carry `Set-Cookie` values for `ttwid`, `msToken` and `tt_csrf_token`).
The parsed SSR and route fixtures stay in `tiktok-rs/tests/fixtures/` because the parser and
mock-server tests run offline against them; they contain public page data only and no session
cookie. `tiktok-rs/tests/fixtures/MANIFEST.md` records the exclusion.

---

## 18. Authentication and sessions (Section 7)

Added 2026-12-14. This section assesses the isolated-WebView login and multi-account design in
`ADR-0015`/`ADR-0016`. It is the most legally exposed part of the package.

### 18.1 The login act is not the problem; the client is

`[A]` A user typing their own password into TikTok's own page, inside a browser engine, is close to
ordinary use. `[F]` But the consumer Terms (§5) prohibit **incorporating the Services into another
program or product** and **automated access** (E27). The native client that runs after the handoff
is that program. The handoff changes how the session is obtained; it does not change what the
program is.

So the sequence is:

1. **Login interaction:** user-driven, TikTok-rendered, closest to permitted.
2. **Session capture:** the app reads its own WebView's cookie store; technically ordinary, but it
   creates a password-equivalent secret in a third-party program.
3. **Native use:** automated HTTP requests with that session; this is the conduct §5 targets.

**A user cannot waive TikTok's terms on the app's behalf.** "The user consented to let the app use
their session" is a statement between user and app; it does not create a licence from TikTok.

### 18.2 The Cookie Policy is transparency, not permission

`[F]` The Cookies Policy (last updated 2024-11-04, E28) explains that `sid_tt` is retained for
**2 months** for login/status and `ttwid` for **1 year**. It describes TikTok's own use of cookies.
It does not authorise a third party to extract them.

`[A]` Quoting the retention period as if it were a permitted storage duration would be a category
error. The app's own retention is governed by data-protection law and by the Terms, not by TikTok's
cookie table.

### 18.3 Multi-account increases exposure

`[A]` Each additional account:

* adds another password-equivalent secret at rest;
* increases the impact of a local compromise;
* increases the chance of cross-account error (a privacy harm to the users);
* makes "personal use" arguments weaker, because a multi-account client looks more like a product.

`ADR-0016` isolates accounts technically. It cannot isolate legal risk.

### 18.4 What would make the mode defensible

Only one of these, in writing:

1. a partner/licence agreement covering the client and session use;
2. a documented TikTok permission for this class of client;
3. a counsel opinion that the specific conduct is lawful in the target jurisdiction **and** a
   decision to accept the contract risk.

Absent all three, the mode remains a private research prototype. `[A]`

---

## 19. Session data Protection (privacy)

`[A]` A session cookie is personal data when linked to an account, and it is a security credential.

| Obligation | Applies because | Engineering requirement |
|---|---|---|
| Lawful basis | storing/using the session is processing | consent or contract necessity, documented; not "because the user clicked sign in" alone |
| Data minimisation | only identity cookies are needed | allow-list; no attestation, no analytics, no profile scraping |
| Storage limitation | sessions expire | delete on sign-out/expiry; no indefinite archive |
| Integrity/confidentiality | credential | OS keyring; active-account-only decryption; redaction |
| Access/erasure | GDPR/CCPA rights | local delete + marker scan; guidance for remote revocation |
| Breach notification | a stolen session is a breach | incident response (`AUTHENTICATION_SECURITY_REVIEW.md` §7) |
| DPIA | high-risk processing (credentials, multi-account) | required before any EU/UK deployment |
| Children | the product shows a general video feed | age gate; do not target children |

`[A]` A privacy policy and a retention schedule are distribution prerequisites, not documentation
nice-to-haves.

---

## 20. Third-party identity providers

`[F]` Google's OAuth native-app guidance states that embedded `WKWebView` authorization returns
`disallowed_useragent` and that the system browser must be used (E30). `[A]` Therefore "Sign in with
Google" is **not** usable inside the isolated WebView, and the system-browser alternative cannot
hand its cookies to the app.

`[U]` Apple, Facebook, LINE, and Kakao policies for embedded WebViews are not verified here. Each
provider's terms apply **in addition** to TikTok's, and a provider's consent screen must not be
automated, hidden, or proxied.

**Engineering consequence:** the login window must surface provider failures honestly and offer
password/phone/QR instead. It must never spoof a user agent, strip a provider's warning, or route
the provider through a native OAuth implementation to fake a web session. `[A]`

---

## 21. V2.1 bottom line and gates

| Question | Answer |
|---|---|
| Is the anonymous client technically feasible? | **Yes** |
| Is it permitted by the consumer Terms? | **No, as written** (E27); counsel may assess enforceability/risk, not grant permission |
| Is the isolated-WebView login technically feasible? | **Yes, mechanically** (E31–E34); end-to-end unverified |
| Does it unlock gated features? | **No evidence**; attestation is independent (E18) |
| Is multi-account technically feasible? | **Yes**, with per-account isolation; tests pending |
| May the authenticated mode be distributed? | **Not on this package's authority**; legal sign-off + authorized-account evidence required |
| May it be built privately for testing? | **Only after** `ADR-0015` acceptance, counsel's view, and written consent from the account owners |

**Gates before any authenticated build leaves the lab:**

1. `ADR-0015`/`ADR-0016` accepted by a human.
2. Counsel opinion recorded for the intended jurisdiction and distribution model.
3. Authorized test accounts; no real-user accounts.
4. `AUTHENTICATION_TEST_PLAN.md` AT1–AT9 closed.
5. A user-facing limitations document that states the gated surfaces and the session-theft residual
   risk.

If gate 2 cannot be met, the correct outcome is **anonymous-only shipping**, not a quieter
authenticated mode.

---

`[H]` (H) Enforcement is uneven in practice — many unofficial clients exist. That is an
observation about risk tolerance, not a licence. This document deliberately does not treat "others
do it" as permission.

# ADR-0011 — The Attestation Boundary Is a Hard Stop

**Status:** Accepted (project policy)
**Date:** 2026-12-14
**Deciders:** architecture research; requires human ratification before implementation
**Related:** `ACCESS_CONTROL_AND_LIMITATIONS.md` (B1–B7), `TECHNICAL_FEASIBILITY_MATRIX.md`,
`LEGAL_AND_COMPLIANCE.md` §2.2, `SECURITY_RESEARCH.md`

---

## Context

TikTok's web edge gates part of its data plane behind a request-signing/attestation layer
(`webmssdk.js`, 247,930 B, E12) and an intermittent WAF challenge (`SlardarWAF`, 1,462 B, E01).
The gated routes return **empty bodies or `400`** without the expected signed parameters
(E18). External research describes the signing parameters (`X-Bogus`, `X-Gnarly`, `msToken`) and
the VM that produces them (E22, `[X]`).

The mission explicitly forbids:

* CAPTCHA/WAF circumvention,
* auth/clearance-cookie forgery,
* request-signing reverse engineering as a means to bypass access controls,
* rate-limit evasion,
* any security-control circumvention.

The project must still be technically honest: the gated capability is not "impossible", it is
**access-controlled**. The architecture needs a way to represent that difference without ever
taking the shortcut.

---

## Decision

**Attestation is modelled as an unavailable capability with a hard stop. It is never implemented,
stubbed, emulated, delegated, or documented as a to-do.**

1. There is **no signing module** in the crate graph and no trait that could accept one.
2. `Availability::AccessControlled(Barrier)` is the only representation. `Barrier` is a documented
   evidence id (`B2`, `B4`, …), not a retry hint.
3. The client detects the gate (empty body, `400`, or WAF stub) and **stops**. It does not retry
   with altered parameters, does not load `webmssdk.js`, does not execute `dd9808.js`, and does
   not replay a clearance cookie.
4. A CI grep fails the build on signing-related identifiers outside documentation
   (`RUST_CLIENT_ARCHITECTURE.md` §14).
5. A unit test asserts that `Capability::FeedPagination`, `SearchResults`, `ItemDetail` (non-SSR)
   and every write are `AccessControlled` in the default capability map. Changing the map
   requires a new ADR and explicit human approval.
6. No plugin system, no script hook, no "bring your own signer" extension point. The absence is
   deliberate and must not be refactored into an interface.

### Clarification — session identity is not attestation (2026-12-14)

`ADR-0015` introduces an opt-in web-session handoff. That does **not** modify this ADR:

* It captures **identity** cookies only (`sessionid`-class, `uid_tt`-class, CSRF, `ttwid`,
  `tt_chain_token`, routing). These establish *who* the session belongs to.
* It **excludes** every attestation/WAF artefact: `msToken`, `_abck`, `bm_sz`, `bm_sv`, `ak_bmsc`,
  `s_v_web_id`, and any signing parameter. These are what this ADR forbids reproducing.
* The deny-list is a CI invariant and a unit test in `session`, not a convention.
* A challenge met by a native request stays terminal. The app does not extract clearance from the
  login WebView, and does not re-inject cookies to solve anything.

The line this ADR draws is therefore unchanged: **the client may hold a session identity; it may
not operate the attestation layer.** If a future change blurs that line, this ADR is violated
regardless of which ADR authorised the feature.

---

## Why not "just detect and let the user supply parameters"?

* It moves the prohibited act into the product's extension surface, which is still the product.
* It makes the boundary a configuration problem and invites a third-party module that does the
  circumvention.
* It breaks the security model: signed parameters are bearer-like and would end up in logs,
  crash reports, and support tickets.

The project may *document* what the barrier is; it may not *operate* it.

---

## Consequences

**Positive**

* The architecture is defensible: no component exists whose purpose is to defeat an access
  control.
* Feature gaps become honest product states, not hidden failures.
* The engineering effort goes to the 90 % that is ordinary client work.

**Negative**

* Feed pagination, search results, profile grids, non-SSR item details, all writes, notifications
  and DMs remain unavailable in the default build.
* Some users will ask for a "full" mode; the answer is a documented limitation, not a setting.
* The client will look less complete than clients that take the shortcut.

**Neutral**

* If TikTok ever publishes an authorised path (partner API, OAuth-scoped web-equivalent access),
  the capability can be added as a new `PageSource` implementation. That is an additive change,
  not a reversal of this ADR.

---

## Enforcement

| Control | Where |
|---|---|
| Capability map test | `core` unit test |
| CI identifier grep | `.github/workflows/ci.yml` |
| No signing trait | code review checklist |
| No WAF solver | code review + grep for `dd9808`, `Slardar` outside classifiers |
| No cookie replay | transport layer has no cookie-injection API |
| Documentation | this ADR + `ACCESS_CONTROL_AND_LIMITATIONS.md` |

---

## Evidence

* `[F]` `webmssdk.js` 247,930 B; signing symbols absent from app bundles (E12).
* `[F]` Gated routes: 0 B / `{"status_code":0}` / `400` (E18).
* `[F]` WAF stub 1,462 B with `SlardarWAF` (E01).
* `[X]` External descriptions of `X-Bogus`/`X-Gnarly`/`msToken` (E22) — recorded, not used.
* `[F]` Developer Terms III.3(a)/(m) prohibit reverse engineering and bypassing access measures
  (`LEGAL_AND_COMPLIANCE.md` §2.1–2.2).

---

## Revisit triggers

* TikTok publishes a documented, permitted way for third-party clients to obtain the gated
  surfaces.
* The project's legal review concludes a specific mechanism is permitted (it would still need a
  new ADR and a security review).
* A change in the edge makes previously open routes gated (the capability map is updated, not the
  boundary).

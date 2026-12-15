# ADR-0012 — HTML-First Data Plane

**Status:** Proposed (for human approval)
**Date:** 2026-12-14
**Deciders:** architecture research
**Supersedes:** the data-plane assumption in `PROPOSED_ARCHITECTURE.md` (V1) and `ADR-0010`
**Related:** `TIKTOK_WEB_ARCHITECTURE.md`, `TIKTOK_NETWORK_INTERFACES.md`,
`RUST_CLIENT_ARCHITECTURE.md`, `API_CAPABILITY_MATRIX.md`

---

## Context

V1 treated the official Developer API as the client's data plane. V2 established that this is
not what the web client does and not what an independent client must use:

* The For You page is **server-rendered** with a
  `__UNIVERSAL_DATA_FOR_REHYDRATION__` island containing the full item objects (E02, E07).
* A profile page SSR-embeds the user object (E03).
* Comments, replies and search suggestions are reachable as **unsigned** `/api/…` routes
  (E15–E17).
* Media is delivered as progressive MP4 from CDN URLs inside those item objects (E19/E20).
* The official API is a narrow, permissioned surface that does not provide a feed, comments, or
  media (V1 `TIKTOK_OFFICIAL_API.md`).

An architecture that starts from the official API cannot represent the observed product. An
architecture that starts from HTML can, and can also use the official API later if it is ever
granted.

---

## Decision

**The primary data plane is the public web surface, parsed defensively: SSR HTML + hydration
islands + unsigned read routes + CDN media + oEmbed. The official API is an optional secondary
source, not a dependency.**

Concretely:

1. `web` fetches HTML and JSON with a plain HTTP client; there is no browser engine.
2. `parser` extracts the island by `<script id="__UNIVERSAL_DATA_FOR_REHYDRATION__">` and parses
   named scopes (`webapp.app-context`, `webapp.biz-context`, `webapp.foryou.video.itemList`,
   `webapp.user-detail`, …).
3. Domain models are converted at the boundary; `core` never sees HTML or wire JSON.
4. Every route is classified as `Available | Limited | AccessControlled | Unverified | Empty`
   before use (the capability map).
5. The official API, if ever used, is a separate `PageSource` implementation behind the same
   traits.

---

## Consequences

**Positive**

* The app can show a real feed, a real profile header, real comments/replies, real suggestions and
  real video from day one.
* No app registration, no client secret, no OAuth broker is required for v1.
* The data plane matches the product: what the web shows is what we parse.
* The official API can be added without touching the UI.

**Negative / risks**

| Risk | Severity | Mitigation |
|---|---|---|
| HTML/JSON shapes change without notice | High | tolerant serde, fixtures, raw-JSON storage, parser fuzz tests, capability fallback |
| WAF intermittently replaces pages | High | explicit `Fetch::Challenge` classification; cache last good sample; honest state |
| Undocumented interfaces have no stability promise | High | isolate in `web`; version-scoped parsers; no assumptions in `core` |
| Terms restrict automated access | High (legal) | separate legal review; not a technical decision (`LEGAL_AND_COMPLIANCE.md`) |
| Island size / nesting attacks | Medium | 4 MiB cap, depth limit, no HTML interpretation |
| Route gating expands | Medium | capability map turns a regression into a visible state, not a crash |

**Neutral**

* The client will always be a *reader* of public surfaces, never a first-class API citizen.

---

## Alternatives considered

| Alternative | Why rejected |
|---|---|
| Official API only (V1) | Cannot provide a feed, comments, or media; would fail the product objective |
| Headless browser / WebView | Prohibited objective; heavyweight; still gated by the same edge |
| Mobile private APIs | Not the web product; higher legal/technical risk; no evidence gathered |
| Hybrid: official API for identity, HTML for content | Adds OAuth complexity for no v1 benefit; identity is anonymous `ttwid` |

---

## Evidence

* `[F]` `/foryou` 457–461 KB with 2 complete items, 4/4 (E02/E26).
* `[F]` `/@tiktok` 414,891 B with `webapp.user-detail`, `itemList: []` (E03).
* `[F]` Island scopes and 2,513 i18n strings (E07–E10).
* `[F]` Comments/replies/suggestions unsigned (E15–E17).
* `[F]` Media 206 with `video/mp4` (E19), 4 variants (E20).
* `[F]` 203 `/api/…` routes in bundles (E13); gated ones return empty/400 (E18).

---

## Revisit triggers

1. The island is removed or its scopes change → re-derive from bundles; fall back to the official
   API if it gains the capability.
2. A documented partner API offers web-equivalent reads → add a `PageSource`, keep HTML as
   fallback.
3. A legal review concludes the web surface is not usable → the product scope must be re-decided
   by humans, not silently downgraded.

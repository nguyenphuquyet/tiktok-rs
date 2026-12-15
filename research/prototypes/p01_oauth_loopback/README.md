# p01 — OAuth 2.0 authorization code + PKCE over a loopback listener

**Classification:** research prototype, no network egress, no credentials.
**Measured:** 2026-12-14. **Verdict:** hypothesis confirmed; one compatibility trap found.

## Objective

TikTok's Desktop Login Kit documents a redirect URI of the shape
`http://127.0.0.1:*/callback/` and *hex-encoded* SHA-256 PKCE challenges
(`https://developers.tiktok.com/docs/en/login-kit-desktop`, last updated 2026-11-26).
Two questions follow that a native client must answer before it writes any auth code:

1. Can a plain Rust process (no embedded browser, no WebView2) own the redirect end-to-end:
   bind `127.0.0.1:0`, receive the query string, validate `state`, hand the `code` to the app?
2. Do RFC 7636 `S256` (base64url) and TikTok's documented hex encoding actually differ, and
   does that difference matter?

## Implementation

* `code_verifier(64)` — 64 characters from the RFC 7636 unreserved set.
* `challenge_s256_rfc` — `base64url_no_pad(sha256(verifier))`.
* `challenge_s256_hex` — lowercase hex of the same digest.
* `Loopback::start` — binds `127.0.0.1:0`, spawns a thread that accepts up to 8 connections
  for a single authorization attempt.
* `handle` — accumulates the request head until `\r\n\r\n`, splits path/query, decodes
  percent-encoding, rejects a path that is not `/callback/` with 404 **without consuming the
  attempt** (browsers request `/favicon.ico`), validates `state`, and distinguishes
  `code` from `error=access_denied`.
* `redirect` — a stand-in for the system browser: one `GET` on a fresh connection, read to EOF.

Scenarios: happy path, wrong `state` (CSRF), noise tolerance, user denial, 20 ephemeral binds.
Three `#[test]`s cover the RFC 7636 appendix B vector, encoding equivalence/inequality, and
query decoding.

## Test procedure

```
cargo build --release
.\target\release\p01_oauth_loopback.exe
```

The binary asserts every scenario and panics on regression; exit code 0 means all passed.

## Measured results

```
PKCE
  verifier length          : 64 (RFC 7636 allows 43..=128)
  chal charset             : unreserved only
  S256 base64url (RFC 7636): 43 chars
  S256 hex (TikTok doc)    : 64 chars

Loopback handshake (happy path)
  bound                    : 127.0.0.1:57238
  redirect status          : 200
  round trip (client side) : 662.1µs
  accept+validate+reply    : 751.7µs
  result                   : Ok(Code { code: "abc123", scopes: Some("user.info.basic,video.list") })

State mismatch
  HTTP status              : 400
  result                   : Err("state mismatch (got \"attacker\")")

Noise tolerance
  /favicon.ico status      : 404
  later /callback/ status  : 200
  result                   : Ok(Code { code: "zzz", scopes: None })

User denial
  HTTP status              : 200
  result                   : Ok(Denied { error: "access_denied" })

Ephemeral port stability (20 binds)
  distinct ports used      : 20/20
```

Both encodings decode to the same 32-byte digest — the server-side check is identical — but
the *string* the client sends must be the one the server expects. They are not interchangeable.

## Defect found and fixed during the run

The first run failed on two counts, both worth recording because they are the kind of thing a
production auth flow would hit:

1. `write!` on `TcpStream` issues several small writes; loopback delivered `GET `/then the
   rest, and a single `read()` returned 4 bytes. Fixed on the server side (read until header
   end) and on the client side (one `write_all`). **A real callback server must not assume one
   read yields the whole request.**
2. Windows reports the server's close-after-reply as `WSAECONNRESET`, not a clean EOF. The
   client read loop now treats `ConnectionReset` as end-of-response.

## Limitations

* Nothing here talks to TikTok. The authorization endpoint is never contacted, so consent
  screens, eligibility errors (`error`/`error_description`), and real TLS latency are untested.
* **The token exchange is out of scope and is the central problem.** `POST
  https://open.tiktokapis.com/v2/oauth/token/` requires `client_secret` as a form field
  (`https://developers.tiktok.com/docs/en/oauth-get-a-user-access-token`, 2026-11-30), and the
  token-management guide states tokens must be obtained "from your server, not from
  client-side code" (`.../login-kit-manage-user-access-tokens`, 2026-11-30). A distributed
  desktop binary cannot keep that secret. See `AUTHENTICATION_ARCHITECTURE.md`.
* One machine, one run; 0.75 ms is loopback TCP, not user-perceived time (the user still has
  to log in and consent in a browser).

## Conclusions

1. The redirect step is **FEASIBLE** natively: no embedded browser is needed for the callback,
   only for the consent page itself, which the system browser can host.
2. The callback path must be static and pre-registered; an ephemeral port is legal only because
   the docs allow a wildcard port. Do not invent a path per session.
3. PKCE encoding is a compatibility trap, not a design choice. Emit hex, and keep the verifier
   length fixed at 64 to stay inside 43..=128 on both readings.
4. This prototype does **not** make desktop OAuth feasible on its own; it removes the
   redirect-mechanics objection and leaves the `client_secret` objection standing.

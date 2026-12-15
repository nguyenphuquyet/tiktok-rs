//! P01 — Native desktop OAuth 2.0 authorization-code + PKCE over a loopback listener.
//!
//! RESEARCH PROTOTYPE. Not product code.
//!
//! What is being validated
//! -----------------------
//! 1. A loopback HTTP listener can be bound on `127.0.0.1` with an ephemeral port
//!    (`http://127.0.0.1:*/callback/` is the shape TikTok's Desktop Login Kit
//!    documentation allows), receive the authorization redirect, validate `state`,
//!    and hand the `code` to the application — with no webview involved.
//! 2. The PKCE pair can be produced with the two encodings that matter:
//!    * RFC 7636 `S256` -> base64url(sha256(verifier))
//!    * TikTok's Desktop Login Kit documentation -> *hex* sha256(verifier)
//!    The prototype prints both so the divergence is visible and measurable.
//! 3. How long the handshake costs on the application side (bind + accept + reply).
//!
//! What is NOT being validated
//! ---------------------------
//! * Nothing here talks to tiktok.com. There are no app credentials, and the
//!   authorization endpoint is never contacted. The "browser" is simulated by a
//!   local HTTP client, so real-world latency, consent screens and account
//!   eligibility are out of scope.
//! * The token exchange is not performed: TikTok's token endpoint requires the
//!   `client_secret` (see research/AUTHENTICATION_ARCHITECTURE.md §4), which is
//!   the central architectural problem this prototype cannot solve.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use base64::Engine;
use rand::Rng;
use sha2::{Digest, Sha256};

// --------------------------------------------------------------------------- PKCE

/// RFC 7636 unreserved character set.
const UNRESERVED: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";

/// A code verifier of `len` unreserved characters (RFC 7636 allows 43..=128).
fn code_verifier(len: usize) -> String {
    assert!((43..=128).contains(&len));
    let mut rng = rand::thread_rng();
    (0..len).map(|_| UNRESERVED[rng.gen_range(0..UNRESERVED.len())] as char).collect()
}

/// RFC 7636 §4.2: BASE64URL-ENCODE(SHA256(ASCII(verifier))), no padding.
fn challenge_s256_rfc(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// TikTok Desktop Login Kit documentation: "hex encoding of SHA256".
fn challenge_s256_hex(verifier: &str) -> String {
    Sha256::digest(verifier.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------------ loopback server

/// One authorization result, as the redirect query delivered it.
#[derive(Debug, PartialEq)]
enum Callback {
    Code { code: String, scopes: Option<String> },
    Denied { error: String },
}

/// A running loopback listener for exactly one authorization attempt.
struct Loopback {
    addr: SocketAddr,
    rx: Receiver<Result<Callback, String>>,
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| percent_decode(v))
    })
}

/// Bind `127.0.0.1:0` (TikTok allows a wildcard port for desktop apps) and serve
/// `/callback/` once. Returns immediately; the redirect is awaited with
/// [`Loopback::wait`].
fn start(expected_state: &str, path: &str) -> std::io::Result<Loopback> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let (tx, rx) = channel();
    let expected_state = expected_state.to_owned();
    let path = path.to_owned();
    std::thread::Builder::new()
        .name("oauth-loopback".into())
        .spawn(move || {
            // One authorization attempt, a handful of connections at most
            // (browsers probe/favicon too), then the listener closes.
            for stream in listener.incoming().take(8) {
                let Ok(stream) = stream else { continue };
                if handle(stream, &path, &expected_state, &tx).is_err() {
                    continue; // malformed or unrelated request: keep waiting
                }
                return; // result delivered
            }
        })?;
    Ok(Loopback { addr, rx })
}

fn handle(
    mut stream: TcpStream,
    path: &str,
    expected_state: &str,
    tx: &std::sync::mpsc::Sender<Result<Callback, String>>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    // `write!` on the client side may issue several small writes, and loopback
    // TCP is free to deliver them as separate segments. Accumulate until the
    // request head is complete rather than trusting a single read.
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if raw.windows(4).any(|w| w == b"\r\n\r\n") || raw.len() > 16 * 1024 {
            break;
        }
    }
    let request = String::from_utf8_lossy(&raw);
    let line = request.lines().next().unwrap_or_default();
    let target = line.split_whitespace().nth(1).unwrap_or_default();
    if std::env::var_os("P01_DEBUG").is_some() {
        eprintln!("[p01] bytes={} line={line:?}", raw.len());
    }
    let (req_path, query) = target.split_once('?').unwrap_or((target, ""));

    if req_path != path {
        // Browsers also ask for /favicon.ico; answer and keep waiting.
        let _ = respond(&mut stream, 404, "Not found");
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "path"));
    }

    let result = match query_param(query, "error") {
        Some(error) => Ok(Callback::Denied { error }),
        None => {
            let state = query_param(query, "state").unwrap_or_default();
            let code = query_param(query, "code").unwrap_or_default();
            if state != expected_state {
                Err(format!("state mismatch (got {state:?})"))
            } else if code.is_empty() {
                Err("no code in redirect".to_owned())
            } else {
                Ok(Callback::Code { code, scopes: query_param(query, "scopes") })
            }
        }
    };
    let (status, body) = match &result {
        Ok(_) => (200, "Authorization received. You can close this window."),
        Err(_) => (400, "Authorization failed. You can close this window."),
    };
    let _ = respond(&mut stream, status, body);
    let _ = tx.send(result);
    Ok(())
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

impl Loopback {
    fn wait(self, timeout: Duration) -> Result<Callback, String> {
        match self.rx.recv_timeout(timeout) {
            Ok(r) => r,
            Err(RecvTimeoutError::Timeout) => Err("timed out waiting for the redirect".to_owned()),
            Err(RecvTimeoutError::Disconnected) => Err("listener stopped".to_owned()),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }
}

// ------------------------------------------------------------------------ scenarios

/// A stand-in for the system browser: one plain GET, like a redirect would issue.
fn redirect(url: &str) -> (u16, String, Duration) {
    let started = Instant::now();
    let rest = url.strip_prefix("http://").expect("http url");
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut stream = TcpStream::connect(authority).expect("connect loopback");
    // One write: a partial first write would be a realistic edge case, but this
    // stand-in for the browser should not manufacture one.
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: {authority}\r\nAccept: text/html\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).unwrap();
    // A server that closes right after replying is normal here; Windows reports
    // that as a reset rather than EOF, so read until either.
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("read: {e}"),
        }
    }
    let elapsed = started.elapsed();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let body = text.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned();
    (status, body, elapsed)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("P01 — OAuth 2.0 + PKCE over a loopback listener (research prototype)\n");

    // ---- 1. PKCE encodings -------------------------------------------------
    let verifier = code_verifier(64);
    let rfc = challenge_s256_rfc(&verifier);
    let hex = challenge_s256_hex(&verifier);
    println!("PKCE");
    println!("  verifier length          : {} (RFC 7636 allows 43..=128)", verifier.len());
    println!("  chal charset             : {}", if verifier.bytes().all(|b| UNRESERVED.contains(&b)) { "unreserved only" } else { "INVALID" });
    println!("  S256 base64url (RFC 7636): {} chars, e.g. {}", rfc.len(), &rfc[..12]);
    println!("  S256 hex (TikTok doc)    : {} chars, e.g. {}", hex.len(), &hex[..12]);
    println!("  -> the two encodings are not interchangeable; TikTok's desktop page");
    println!("     states hex, RFC 7636 states base64url. Both are emitted here.\n");

    // ---- 2. Happy path -----------------------------------------------------
    let state = "st-9f2c1a7b";
    let lb = start(state, "/callback/")?;
    let bound = lb.addr;
    let url = format!("{}?code=abc123&scopes=user.info.basic%2Cvideo.list&state={state}", lb.url("/callback/"));
    let t0 = Instant::now();
    let (status, _body, rtt) = redirect(&url);
    let result = lb.wait(Duration::from_secs(5));
    let handshake = t0.elapsed();
    println!("Loopback handshake (happy path)");
    println!("  bound                    : {bound}");
    println!("  redirect status          : {status}");
    println!("  round trip (client side) : {rtt:?}");
    println!("  accept+validate+reply    : {handshake:?}");
    println!("  result                   : {result:?}");

    match &result {
        Ok(Callback::Code { code, scopes }) => {
            assert_eq!(code, "abc123");
            assert_eq!(scopes.as_deref(), Some("user.info.basic,video.list"));
        }
        other => panic!("expected a code, got {other:?}"),
    }

    // ---- 3. CSRF: wrong state must be refused ------------------------------
    let lb = start(state, "/callback/")?;
    let (status, _b, _) = redirect(&format!("{}?code=abc&state=attacker", lb.url("/callback/")));
    let refused = lb.wait(Duration::from_secs(5));
    println!("\nState mismatch");
    println!("  HTTP status              : {status}");
    println!("  result                   : {refused:?}");
    assert_eq!(status, 400);
    assert!(refused.is_err());

    // ---- 4. Unrelated paths do not consume the attempt ---------------------
    let lb = start(state, "/callback/")?;
    let (favicon, _, _) = redirect(&lb.url("/favicon.ico"));
    let (ok, _, _) = redirect(&format!("{}?code=zzz&state={state}", lb.url("/callback/")));
    let after = lb.wait(Duration::from_secs(5));
    println!("\nNoise tolerance");
    println!("  /favicon.ico status      : {favicon}");
    println!("  later /callback/ status  : {ok}");
    println!("  result                   : {after:?}");
    assert_eq!(favicon, 404);
    assert_eq!(after, Ok(Callback::Code { code: "zzz".into(), scopes: None }));

    // ---- 5. User denial ----------------------------------------------------
    let lb = start(state, "/callback/")?;
    let (denied_status, _, _) = redirect(&format!("{}?error=access_denied&state={state}", lb.url("/callback/")));
    let denied = lb.wait(Duration::from_secs(5));
    println!("\nUser denial");
    println!("  HTTP status              : {denied_status}");
    println!("  result                   : {denied:?}");
    assert!(matches!(denied, Ok(Callback::Denied { .. })));

    // ---- 6. Port wildcard repeatability ------------------------------------
    println!("\nEphemeral port stability (20 binds)");
    let mut addrs = Vec::new();
    for _ in 0..20 {
        let lb = start("s", "/callback/")?;
        addrs.push(lb.addr.port());
    }
    let unique = addrs.iter().collect::<std::collections::BTreeSet<_>>().len();
    println!("  distinct ports used      : {unique}/20 (all loopback, all ephemeral)");
    assert!(addrs.iter().all(|p| *p != 0));

    println!("\nP01 conclusions");
    println!("  * A native process can own the redirect with a loopback listener: no");
    println!("    embedded browser is needed for the redirect step itself.");
    println!("  * The callback path must be static and registered ahead of time; an");
    println!("    ephemeral port is fine only because the docs allow a wildcard port.");
    println!("  * The PKCE encoding is a compatibility trap, not a design question.");
    println!("  * This says nothing about the token exchange, which needs client_secret.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifier_is_unreserved_and_bounded() {
        for len in [43, 64, 128] {
            let v = code_verifier(len);
            assert_eq!(v.len(), len);
            assert!(v.bytes().all(|b| UNRESERVED.contains(&b)));
        }
    }

    #[test]
    fn rfc_and_tiktok_encodings_differ_and_are_stable() {
        // RFC 7636 appendix B test vector.
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let rfc = challenge_s256_rfc(v);
        assert_eq!(rfc, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");

        // Hex form: same 32-byte digest, different alphabet. Decoding both must
        // yield identical bytes, which is the only thing that matters for the
        // server-side check.
        let hex = challenge_s256_hex(v);
        assert_eq!(hex.len(), 64);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        let from_hex: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let from_rfc = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(rfc).unwrap();
        assert_eq!(from_hex, from_rfc);
        assert_ne!(hex, rfc);
    }

    #[test]
    fn query_params_decode() {
        assert_eq!(query_param("code=a%2Bb+c&state=s", "code").as_deref(), Some("a+b c"));
        assert_eq!(query_param("code=x", "state"), None);
    }
}

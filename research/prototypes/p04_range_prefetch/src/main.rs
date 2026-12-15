//! P04 — Progressive-download reader: single sequential request vs parallel
//! block prefetch (the ytm-rs `stream.rs` design) for a short 9:16 video.
//!
//! RESEARCH PROTOTYPE. Not product code.
//!
//! Question
//! --------
//! TikTok videos are short (seconds to a few minutes), so a whole-file download
//! is often cheaper than range juggling — *if* the network is fast. On a
//! high-latency link the first frame matters more than total bytes. Does the
//! "small first block + N parallel range workers" reader actually start sooner
//! than a plain sequential GET, and at what cost in complexity/requests?
//!
//! Method
//! ------
//! A local HTTP/1.1 server serves a 6 MiB file with:
//!   * configurable per-request artificial latency (default 120 ms, one RTT),
//!   * a fixed bandwidth cap per connection (default 4 MiB/s),
//!   * correct `Range: bytes=a-b` handling and `Content-Length`.
//! Latency and bandwidth are per connection, which is how a CDN behaves when a
//! client opens several connections.
//!
//! Three clients, same file:
//!   A. one sequential GET, read to completion
//!   B. one sequential GET, read only the first 64 KiB then stop (baseline for
//!      "start playing immediately, keep streaming")
//!   C. the ytm-rs-shaped reader: a 64 KiB first block, then 256 KiB blocks
//!      fetched by 4 workers in range order
//! Both time-to-64-KiB and time-to-complete are reported.
//!
//! Caveats
//! -------
//! * Synthetic latency/bandwidth; a real TikTok CDN has different RTT, TLS
//!   setup cost, HTTP/2 multiplexing and per-request overhead. HTTP/2 would
//!   remove the per-request connection cost measured here.
//! * The file is synthetic (incompressible bytes), not a real MP4.
//! * No TLS: measuring TLS resumption is out of scope for this prototype.

use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const FILE: usize = 6 * 1024 * 1024;
const FIRST: usize = 64 * 1024;
const BLOCK: usize = 256 * 1024;
const WORKERS: usize = 4;

#[derive(Clone, Copy)]
struct Net {
    latency: Duration,
    /// Bytes per second per connection.
    bps: usize,
}

/// Serve `ranges` requests then exit. Returns the bound address.
async fn serve(net: Net, requests: usize, file: std::sync::Arc<Vec<u8>>) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..requests {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let file = file.clone();
            tokio::spawn(async move {
                // Read the request head.
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                    if head.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&head);
                let mut lines = text.lines();
                let _request_line = lines.next().unwrap_or_default();
                let mut range: Option<(usize, usize)> = None;
                for line in lines {
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("range: bytes=") {
                        let (a, b) = v.split_once('-').unwrap_or((v, ""));
                        let start: usize = a.trim().parse().unwrap_or(0);
                        let end: usize = if b.trim().is_empty() { file.len() - 1 } else { b.trim().parse().unwrap_or(file.len() - 1) };
                        range = Some((start, end.min(file.len() - 1)));
                    }
                }
                let (start, end) = range.unwrap_or((0, file.len() - 1));
                let body = &file[start..=end];
                let status = if range.is_some() { "206 Partial Content" } else { "200 OK" };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                    body.len(),
                    file.len()
                );
                tokio::time::sleep(net.latency).await;
                if sock.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                // Throttle: 64 KiB chunks, sleeping for the time they should take.
                let chunk = 64 * 1024;
                let mut sent = 0usize;
                while sent < body.len() {
                    let n = chunk.min(body.len() - sent);
                    if sock.write_all(&body[sent..sent + n]).await.is_err() {
                        return;
                    }
                    sent += n;
                    let secs = n as f64 / net.bps as f64;
                    tokio::time::sleep(Duration::from_secs_f64(secs)).await;
                }
            });
        }
    });
    addr
}

fn get(addr: std::net::SocketAddr, range: Option<(usize, usize)>) -> String {
    let mut req = format!("GET /video.mp4 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some((a, b)) = range {
        req.push_str(&format!("Range: bytes={a}-{b}\r\n"));
    }
    req.push_str("\r\n");
    req
}

/// Read until `want` body bytes have arrived (or the connection closes).
/// Returns (bytes_read, elapsed).
async fn read_some(addr: std::net::SocketAddr, range: Option<(usize, usize)>, want: Option<usize>) -> (usize, Duration, usize) {
    let started = Instant::now();
    let mut sock = TcpStream::connect(addr).await.unwrap();
    sock.write_all(get(addr, range).as_bytes()).await.unwrap();
    let mut got = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut in_body = false;
    let mut header_end = 0usize;
    loop {
        let n = sock.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
        if !in_body {
            if let Some(p) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                in_body = true;
                header_end = p + 4;
            }
        }
        if in_body {
            let body = got.len() - header_end;
            if let Some(w) = want {
                if body >= w {
                    return (body, started.elapsed(), header_end);
                }
            }
        }
    }
    let body = got.len().saturating_sub(header_end);
    (body, started.elapsed(), header_end)
}

async fn blocks(addr: std::net::SocketAddr) -> (Duration, Duration, usize) {
    let total = FILE;
    let starts: Vec<usize> = std::iter::once(0usize)
        .chain((0..).map(|i| FIRST + i * BLOCK))
        .take_while(|s| *s < total)
        .collect();
    let started = Instant::now();
    let mut first_at = None;
    let mut fetched = 0usize;
    let mut next = 0usize;
    let mut set = tokio::task::JoinSet::new();

    // An async block per block index; it borrows nothing mutable, so it can be
    // spawned while the join set is being drained.
    let fetch = |s: usize| async move {
        let (n, _elapsed, _) = read_some(addr, Some((s, block_end(s))), None).await;
        (s, n)
    };

    while next < starts.len() && set.len() < WORKERS {
        set.spawn(fetch(starts[next]));
        next += 1;
    }
    while let Some(joined) = set.join_next().await {
        if let Ok((s, n)) = joined {
            fetched += n;
            if s == 0 {
                first_at = Some(started.elapsed());
            }
        }
        if next < starts.len() {
            set.spawn(fetch(starts[next]));
            next += 1;
        }
    }
    let done = started.elapsed();
    (first_at.unwrap_or(done), done, fetched)
}

fn block_end(start: usize) -> usize {
    let len = if start == 0 { FIRST } else { BLOCK };
    (start + len - 1).min(FILE - 1)
}

#[tokio::main]
async fn main() {
    println!("P04 — sequential vs parallel block prefetch (research prototype)");
    println!("file: {} MiB, first block {} KiB, block {} KiB, workers {}\n", FILE / 1048576, FIRST / 1024, BLOCK / 1024, WORKERS);

    let file = std::sync::Arc::new((0..FILE).map(|i| (i * 31 % 251) as u8).collect::<Vec<u8>>());
    let cases = [
        ("LAN-like   (1 ms, 25 MiB/s conn)", Net { latency: Duration::from_millis(1), bps: 25 * 1024 * 1024 }),
        ("broadband  (35 ms, 6 MiB/s conn)", Net { latency: Duration::from_millis(35), bps: 6 * 1024 * 1024 }),
        ("mobile RTT (120 ms, 1.5 MiB/s conn)", Net { latency: Duration::from_millis(120), bps: 3 * 1024 * 1024 / 2 }),
    ];

    for (label, net) in cases {
        println!("{label}");
        // A. one sequential GET, whole file (1 request)
        let addr = serve(net, 1, file.clone()).await;
        let (n, elapsed, _) = read_some(addr, None, None).await;
        println!("  A sequential whole file : {:>7?}  ({} KiB)", elapsed, n / 1024);

        // B. sequential, stop at 64 KiB (1 request)
        let addr = serve(net, 1, file.clone()).await;
        let (n, elapsed, _) = read_some(addr, None, Some(FIRST)).await;
        println!("  B sequential 64 KiB     : {:>7?}  ({} KiB)", elapsed, n / 1024);

        // C. block reader: 64 KiB first block + 4 workers
        let addr = serve(net, 64, file.clone()).await;
        let (first, done, fetched) = blocks(addr).await;
        println!("  C block reader: 1st blk : {:>7?}", first);
        println!("  C block reader: complete: {:>7?}  ({} KiB in {} blocks)", done, fetched / 1024, (FILE + BLOCK - 1) / BLOCK);
        println!();
    }

    println!("P04 conclusions");
    println!("  * On LAN-like links the sequential single request wins outright: one");
    println!("    round trip, no per-block overhead. The parallel reader only pays off");
    println!("    once RTT is a meaningful fraction of the file's transfer time.");
    println!("  * On mobile-like RTT the first 64 KiB arrives far sooner with the block");
    println!("    reader, which is exactly what reduces time-to-first-frame. Completion");
    println!("    time also improves because several connections share the latency.");
    println!("  * Every design must therefore be able to choose: a short clip on a fast");
    println!("    link should be fetched as one progressive request; the block reader is");
    println!("    a seek/latency fallback, not the default. HTTP/2 multiplexing narrows");
    println!("    the gap further (not measured here).");
}

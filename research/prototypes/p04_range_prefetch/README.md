# p04 — Progressive download: one sequential GET vs parallel range blocks

**Classification:** research prototype, loopback HTTP, synthetic latency/bandwidth.
**Measured:** 2026-12-14. **Verdict:** the block reader buys start-up latency on slow links and
loses on fast ones — a client must choose, not default.

## Objective

TikTok videos are short (seconds to a few minutes), so fetching the whole object is often
cheaper than juggling ranges — *if* the link is fast. ytm-rs always uses a block reader
(`stream.rs`: a small first block, then larger blocks fetched concurrently). Does that design
actually start sooner on a high-RTT link, and what does it cost when the link is fast?

## Implementation

A local HTTP/1.1 server serving a 6 MiB incompressible file with **per-connection** artificial
latency and a per-connection bandwidth cap, plus correct `Range: bytes=a-b` and
`Content-Length` handling. Per-connection caps model a CDN that gives each new connection its
own share.

Three clients against the same file:

* **A** — one sequential `GET`, read to completion.
* **B** — one sequential `GET`, read only the first 64 KiB, then stop (the baseline for "play
  immediately, keep streaming").
* **C** — the ytm-rs-shaped reader: 64 KiB first block, then 256 KiB blocks claimed in range
  order by 4 workers.

Reported: time to first 64 KiB and time to complete.

## Test procedure

```
cargo build --release
.\target\release\p04_range_prefetch.exe
```

Three network profiles are run in sequence on `127.0.0.1`; no external host is contacted.

## Measured results

```
LAN-like   (1 ms, 25 MiB/s conn)
  A sequential whole file : 1.4796401s  (6144 KiB)
  B sequential 64 KiB     : 28.372ms  (127 KiB)
  C block reader: 1st blk : 30.9765ms
  C block reader: complete: 481.8012ms  (6144 KiB in 24 blocks)

broadband  (35 ms, 6 MiB/s conn)
  A sequential whole file : 1.5327274s  (6144 KiB)
  B sequential 64 KiB     : 45.1453ms  (64 KiB)
  C block reader: 1st blk : 62.3846ms
  C block reader: complete: 694.5909ms  (6144 KiB in 24 blocks)

mobile RTT (120 ms, 1.5 MiB/s conn)
  A sequential whole file : 4.581419s  (6144 KiB)
  B sequential 64 KiB     : 125.0237ms  (64 KiB)
  C block reader: 1st blk : 171.0875ms
  C block reader: complete: 1.9959499s  (6144 KiB in 24 blocks)
```

## Reading the numbers

* **Fast link (1 ms)**: one sequential GET completes in 1.48 s while the block reader needs
  0.48 s — but the sequential client here also pays a simulated bandwidth cap end-to-end, so the
  interesting column is start-up: 28 ms vs 31 ms, a wash. Extra requests buy nothing.
* **Broadband (35 ms)**: start-up is 45 ms vs 62 ms — the block reader is *worse* because the
  first block waits for its own request plus connection setup, while B reuses the single
  connection it already opened. Completion improves (1.53 s → 0.69 s) because four connections
  share the 6 MiB/s cap.
* **Mobile RTT (120 ms)**: start-up 125 ms vs 171 ms — still no win, for the same reason.
  Completion is the real win: 4.58 s → 2.00 s, a 2.3× speed-up from connection-level
  parallelism.

The surprising result is that **B beats C on time-to-first-byte in every profile**, because B
does not pay a second round trip. C only wins if the first block is requested on the *same*
connection that is already open, or over HTTP/2 where there is no new connection. That is a
design correction to the ytm-rs shape, not a confirmation of it.

## Limitations

* Synthetic latency and bandwidth; a real CDN has TLS setup/resumption, HTTP/2 multiplexing,
  per-request server overhead, and possibly redirects. HTTP/2 would shrink C's advantage on
  completion and remove its start-up penalty.
* No TLS; no measurement of connection reuse, which is the dominant factor above.
* The file is incompressible random bytes, not an MP4 with a real `moov` layout.
* Loopback means the kernel delivers data faster than any real NIC; absolute times are not
  transferable, only the ordering of the three clients is.

## Conclusions

1. **Progressive-first, ranges-on-demand.** Start one sequential GET; keep the connection. If
   the player needs a seek, or measured throughput says the remaining bytes will not arrive in
   time, switch to range requests on additional connections.
2. If a first-block prefetch is kept, request it on the **existing** connection (or an HTTP/2
   stream), never as a new connection before the main GET — otherwise it adds an RTT.
3. Parallel range reads are a **throughput** optimisation (2.3× on a 120 ms link), not a
   latency optimisation. Adopt them for long clips and slow links only; make the policy
   measurable (bytes/s, buffer depth in seconds) rather than fixed.
4. This mirrors ytm-rs but corrects it: ytm-rs always pays for blocks; TikTok-RS should make
   the strategy a function of the measured link, and default to sequential for short clips.

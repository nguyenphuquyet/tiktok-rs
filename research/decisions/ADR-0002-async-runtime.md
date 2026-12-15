# ADR-0002 — Async Runtime and Threading Model

**Status:** Accepted
**Date:** 2026-12-14
**Related:** `PROPOSED_ARCHITECTURE.md` §4, `MEDIA_PIPELINE_ARCHITECTURE.md` §2

---

## Context

The app has four kinds of concurrent work with different needs:

1. Network I/O with timeouts, cancellation, and dozens of in-flight requests (API, covers).
2. Blocking file/SQLite I/O that must not stall the event loop.
3. A UI event loop that must never block and must present at 60 fps.
4. A media engine whose render API has **strict** threading rules: all `mpv_render_*` calls on one
   thread, never call normal libmpv functions from it, and with advanced control a violation is a
   hard deadlock (`render.h`, "Threading").

One runtime cannot serve all four; the decision is how to split them.

## Decision

* **`tokio` multi-thread** runtime, created and owned by the binary, for all network/async work.
* **The UI thread is not async.** It is the `winit` event loop; it communicates with the core via
  bounded channels only.
* **Blocking work** (SQLite writes, file I/O, image decode) runs on `tokio::task::spawn_blocking`
  with a bounded pool (≤ 4).
* **The media render thread is a dedicated OS thread**, not a tokio worker, and owns the only
  `mpv_render_context`.
* mpv's core has its own internal threads; the app never touches them directly.

## Alternatives considered

| Option | Why rejected |
|---|---|
| `async-std` | In maintenance mode; smaller ecosystem; no advantage |
| `smol` / `async-executor` | Lighter, but fewer integrations (reqwest, TLS, timers) and no benefit at this scale |
| Threads only, no async | Cancellation/timeouts for HTTP become manual; connection pooling and backoff harder to express |
| One runtime for everything including the render loop | Blocks worker threads on `mpv_render_context_render`, which blocks until the frame's display time — this starves the runtime |
| `tokio` current-thread | Insufficient for parallel cover fetches + DB writes without manual multiplexing |

## Consequences

**Positive**

* Clear ownership: UI thread renders, runtime does I/O, render thread draws video.
* `CancellationToken`s let a scrolled-away item cancel its in-flight requests cleanly.
* `spawn_blocking` keeps SQLite off the reactor.

**Negative / risks**

* Two concurrency models (async + dedicated threads) must be documented and enforced.
* A blocking call accidentally made on a runtime worker will stall unrelated requests; mitigate
  with `tokio-console` in dev and a clippy review rule.
* Channel backpressure must be explicit (bounded channels, coalesced progress events), or a slow
  UI becomes an unbounded memory queue.

## Invariants (must hold in review)

1. No `block_on` inside the runtime.
2. No `std::sync::Mutex` held across `.await`.
3. No `mpv_*` call from a tokio worker.
4. UI → app sends are `try_send` for high-frequency events (`Progress`), `send` for commands.
5. Runtime is shut down after the render thread stops, so no callback fires into a dead runtime.

## Evidence

* `[F]` ytm-rs uses `tokio` multi-thread with `rt-multi-thread`, `macros`, `sync`, `time`, `net`,
  `io-util` (`Cargo.toml:41`) and a UI-thread + channel topology (`src/backend.rs`), which is the
  same shape proposed here.
* `[F]` mpv threading contract, `include/mpv/render.h`, fetched 2026-12-14.

## Revisit triggers

* A need for real-time priority audio/video scheduling beyond what mpv provides.
* `tokio` becoming unsuitable (it will not).
* The engine changing to one that is async-native (none is).
